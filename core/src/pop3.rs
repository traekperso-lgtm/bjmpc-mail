//! POP3 (RFC 1939) : client minimal TLS / STARTTLS (STLS) et relève vers l'archive.
//! POP3 ne connaît qu'une boîte : tout arrive dans « Boîte de réception ».

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};

use anyhow::{anyhow, bail, Result};

use crate::account::{Security, ServerConf};
use crate::net;
use crate::store::Archive;

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub struct Pop3 {
    io: BufReader<Box<dyn Stream>>,
}

impl Pop3 {
    pub fn connect(conf: &ServerConf) -> Result<Pop3> {
        let tcp = net::tcp(&conf.host, conf.port)?;
        match conf.security {
            Security::Tls => {
                let tls = net::tls_wrap(conf, tcp)?;
                let mut p = Pop3 { io: BufReader::new(Box::new(tls)) };
                p.ok_line()?;
                Ok(p)
            }
            Security::Starttls => {
                let mut plain = BufReader::new(tcp);
                let mut line = String::new();
                plain.read_line(&mut line)?;
                if !line.starts_with("+OK") {
                    bail!("serveur POP3 : {}", line.trim());
                }
                plain.get_mut().write_all(b"STLS\r\n")?;
                line.clear();
                plain.read_line(&mut line)?;
                if !line.starts_with("+OK") {
                    bail!("le serveur POP3 refuse STARTTLS : {}", line.trim());
                }
                let tls = net::tls_wrap(conf, plain.into_inner())?;
                Ok(Pop3 { io: BufReader::new(Box::new(tls)) })
            }
        }
    }

    fn ok_line(&mut self) -> Result<String> {
        let mut line = String::new();
        if self.io.read_line(&mut line)? == 0 {
            bail!("connexion POP3 fermée par le serveur");
        }
        if line.starts_with("+OK") {
            Ok(line.trim_end().to_string())
        } else {
            Err(anyhow!("erreur POP3 : {}", line.trim()))
        }
    }

    fn cmd(&mut self, c: &str) -> Result<String> {
        self.io.get_mut().write_all(format!("{c}\r\n").as_bytes())?;
        self.io.get_mut().flush()?;
        self.ok_line()
    }

    /// Lit une réponse multiligne terminée par ".", avec retrait du « dot-stuffing ».
    fn multiline(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            if self.io.read_until(b'\n', &mut line)? == 0 {
                bail!("réponse POP3 interrompue");
            }
            if line == b".\r\n" || line == b".\n" {
                break;
            }
            if line.starts_with(b"..") {
                out.extend_from_slice(&line[1..]);
            } else {
                out.extend_from_slice(&line);
            }
        }
        Ok(out)
    }

    pub fn login(&mut self, user: &str, pass: &str) -> Result<()> {
        self.cmd(&format!("USER {user}"))?;
        self.cmd(&format!("PASS {pass}")).map_err(|_| anyhow!("identifiant ou mot de passe POP3 refusé"))?;
        Ok(())
    }

    /// (numéro, identifiant unique) de chaque message.
    pub fn uidl(&mut self) -> Result<Vec<(u32, String)>> {
        self.cmd("UIDL")?;
        let data = self.multiline()?;
        Ok(String::from_utf8_lossy(&data)
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?.parse().ok()?, it.next()?.to_string()))
            })
            .collect())
    }

    pub fn retr(&mut self, n: u32) -> Result<Vec<u8>> {
        self.cmd(&format!("RETR {n}"))?;
        self.multiline()
    }

    pub fn dele(&mut self, n: u32) -> Result<()> {
        self.cmd(&format!("DELE {n}")).map(|_| ())
    }

    pub fn quit(mut self) -> Result<()> {
        self.cmd("QUIT").map(|_| ())
    }
}

/// Relève POP3 : télécharge les nouveaux messages, puis supprime du serveur
/// ceux qui sont archivés depuis plus de `leave_days` jours (si défini).
pub fn sync(
    archive: &Archive,
    account_id: &str,
    account_email: &str,
    conf: &ServerConf,
    user: &str,
    pass: &str,
    leave_days: Option<u32>,
    progress: &dyn Fn(usize, usize),
) -> Result<usize> {
    let folder_id = archive.upsert_folder(account_id, "INBOX", "Boîte de réception", "inbox")?;
    let mut state = archive.folder_state(folder_id)?;
    let mut first_seen: serde_json::Map<String, serde_json::Value> =
        state.get("first_seen").and_then(|v| v.as_object()).cloned().unwrap_or_default();

    let mut p = Pop3::connect(conf)?;
    p.login(user, pass)?;
    let list = p.uidl()?;
    let known = archive.known_remote_ids(folder_id)?;
    let todo: Vec<&(u32, String)> = list.iter().filter(|(_, uid)| !known.contains_key(uid)).collect();
    let now = chrono::Utc::now().timestamp();
    let mut new = 0;
    for (i, (n, uid)) in todo.iter().enumerate() {
        let raw = p.retr(*n)?;
        if archive.save_message(account_email, account_id, folder_id, uid, &raw, false, false)?.new {
            new += 1;
        }
        first_seen.entry(uid.clone()).or_insert(now.into());
        progress(i + 1, todo.len());
    }
    let present: HashSet<String> = list.iter().map(|(_, u)| u.clone()).collect();
    if let Some(days) = leave_days {
        let limit = now - days as i64 * 86_400;
        for (n, uid) in &list {
            let archived = known.contains_key(uid) || first_seen.contains_key(uid);
            let old = first_seen.get(uid).and_then(|v| v.as_i64()).map(|t| t < limit).unwrap_or(false);
            if archived && old {
                p.dele(*n)?;
            }
        }
    }
    p.quit()?;
    archive.mark_missing(folder_id, &present)?;
    first_seen.retain(|k, _| present.contains(k));
    state["first_seen"] = serde_json::Value::Object(first_seen);
    archive.set_folder_state(folder_id, &state)?;
    Ok(new)
}
