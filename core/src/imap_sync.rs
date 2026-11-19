//! IMAP : synchronisation complète de tous les dossiers vers l'archive locale,
//! et actions (lu/non lu, suppression, copie dans « Envoyés »).
//! Utilisé pour les comptes IMAP classiques et pour Gmail (authentification XOAUTH2).

use std::collections::{HashMap, HashSet};
use std::net::TcpStream;

use anyhow::{anyhow, Result};
use imap::types::{Flag, NameAttribute};
use native_tls::TlsStream;

use crate::account::{Security, ServerConf};
use crate::net;
use crate::store::Archive;

pub type Session = imap::Session<TlsStream<TcpStream>>;

pub enum Auth {
    Password { user: String, pass: String },
    XOAuth2 { user: String, token: String },
}

struct XOAuth2<'a> {
    user: &'a str,
    token: &'a str,
}

impl imap::Authenticator for XOAuth2<'_> {
    type Response = String;
    fn process(&self, _challenge: &[u8]) -> String {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

pub fn connect(conf: &ServerConf, auth: &Auth) -> Result<Session> {
    let tcp = net::tcp(&conf.host, conf.port)?;
    let tls = net::tls_connector(conf)?;
    let client = match conf.security {
        Security::Tls => {
            let stream = tls.connect(&conf.host, tcp).map_err(|e| anyhow!("échec TLS avec {} : {e}", conf.host))?;
            let mut c = imap::Client::new(stream);
            c.read_greeting()?;
            c
        }
        Security::Starttls => {
            let mut c = imap::Client::new(tcp);
            c.read_greeting()?;
            c.secure(&conf.host, &tls)?
        }
    };
    let session = match auth {
        Auth::Password { user, pass } => client.login(user, pass).map_err(|(e, _)| anyhow!("connexion IMAP refusée : {e}"))?,
        Auth::XOAuth2 { user, token } => client
            .authenticate("XOAUTH2", &XOAuth2 { user, token })
            .map_err(|(e, _)| anyhow!("authentification OAuth2 IMAP refusée : {e}"))?,
    };
    Ok(session)
}

/// Rôle déclaré par le serveur (RFC 6154 SPECIAL-USE), s'il existe.
fn special_use(attrs: &[NameAttribute]) -> Option<&'static str> {
    for a in attrs {
        if let NameAttribute::Custom(c) = a {
            match c.to_ascii_lowercase().as_str() {
                "\\sent" => return Some("sent"),
                "\\drafts" => return Some("drafts"),
                "\\trash" => return Some("trash"),
                "\\junk" => return Some("junk"),
                "\\archive" => return Some("archive"),
                _ => {}
            }
        }
    }
    None
}

/// Rôle d'un dossier, d'après ses attributs SPECIAL-USE ou son nom.
fn folder_role(name: &str, attrs: &[NameAttribute]) -> &'static str {
    for a in attrs {
        if let NameAttribute::Custom(c) = a {
            match c.to_ascii_lowercase().as_str() {
                "\\sent" => return "sent",
                "\\drafts" => return "drafts",
                "\\trash" => return "trash",
                "\\junk" => return "junk",
                "\\archive" => return "archive",
                _ => {}
            }
        }
    }
    let n = name.to_lowercase();
    let last = n.rsplit(['/', '.']).next().unwrap_or(&n);
    match last {
        "inbox" => "inbox",
        "sent" | "sent items" | "sent messages" | "envoyés" | "éléments envoyés" | "messages envoyés" => "sent",
        "drafts" | "brouillons" => "drafts",
        "trash" | "deleted items" | "deleted messages" | "corbeille" | "éléments supprimés" => "trash",
        "junk" | "spam" | "courrier indésirable" | "indésirables" => "junk",
        "archive" | "archives" => "archive",
        _ if n == "inbox" => "inbox",
        _ => "",
    }
}

fn display_name(remote: &str, role: &str, delim: Option<&str>) -> String {
    match role {
        "inbox" => "Boîte de réception".into(),
        "sent" => "Envoyés".into(),
        "drafts" => "Brouillons".into(),
        "trash" => "Corbeille".into(),
        "junk" => "Indésirables".into(),
        "archive" => "Archives".into(),
        _ => {
            let d = delim.unwrap_or("/");
            let decoded = decode_modified_utf7(remote);
            decoded.split(d).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" › ")
        }
    }
}

/// Décodage des noms de dossiers IMAP (UTF-7 modifié, RFC 3501 §5.1.3), ex. « Envoy&AOk-s ».
pub fn decode_modified_utf7(s: &str) -> String {
    use base64::Engine as _;
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(j) = rest.find('-') else {
            out.push('&');
            break;
        };
        let chunk = &rest[..j];
        rest = &rest[j + 1..];
        if chunk.is_empty() {
            out.push('&');
            continue;
        }
        let b64 = chunk.replace(',', "/");
        let decoded = base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64.as_bytes()).unwrap_or_default();
        let units: Vec<u16> = decoded.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        out.push_str(&String::from_utf16_lossy(&units));
    }
    out.push_str(rest);
    out
}

pub struct Progress<'a> {
    pub folder: &'a str,
    pub done: usize,
    pub total: usize,
}

#[derive(Default, Debug)]
pub struct Stats {
    pub new_messages: usize,
    pub removed_on_server: usize,
}

/// Synchronise tous les dossiers d'un compte IMAP.
/// - télécharge les messages absents de l'archive, les plus récents d'abord ;
/// - met à jour l'état lu/non lu ;
/// - marque « hors serveur » ce qui a été supprimé à distance (sans rien effacer localement).
pub fn sync(
    archive: &Archive,
    account_id: &str,
    account_email: &str,
    session: &mut Session,
    gmail: bool,
    progress: &dyn Fn(Progress),
) -> Result<Stats> {
    let mut stats = Stats::default();
    let names = session.list(None, Some("*"))?;
    // Rôles déclarés par le serveur : ils priment sur la reconnaissance par le nom
    // (évite deux dossiers « Envoyés » quand le serveur a « Sent » et « Envoyés »).
    let declared: HashSet<&'static str> = names.iter().filter_map(|n| special_use(n.attributes())).collect();
    let mut folders: Vec<(String, String, String)> = vec![];
    for n in names.iter() {
        let attrs = n.attributes();
        if attrs.iter().any(|a| matches!(a, NameAttribute::NoSelect)) {
            continue;
        }
        // Gmail : « Tous les messages », « Important » et « Suivis » dupliquent les autres libellés.
        if gmail
            && attrs.iter().any(|a| matches!(a, NameAttribute::Custom(c) if ["\\all", "\\important", "\\flagged"].contains(&c.to_ascii_lowercase().as_str())))
        {
            continue;
        }
        let mut role = folder_role(n.name(), attrs);
        if special_use(attrs).is_none() && declared.contains(role) {
            role = "";
        }
        folders.push((n.name().to_string(), display_name(n.name(), role, n.delimiter()), role.to_string()));
    }
    drop(names);
    // Si le libellé français d'un dossier spécial existe déjà comme vrai dossier
    // (ex. « Sent » + « Envoyés »), on garde le nom réel du dossier spécial.
    let real: Vec<String> = folders.iter().filter(|f| f.2.is_empty()).map(|f| f.1.to_lowercase()).collect();
    for f in folders.iter_mut() {
        if !f.2.is_empty() && f.2 != "inbox" && real.contains(&f.1.to_lowercase()) {
            f.1 = decode_modified_utf7(&f.0);
        }
    }

    for (remote, name, role) in folders {
        let folder_id = archive.upsert_folder(account_id, &remote, &name, &role)?;
        let mb = match session.select(&remote) {
            Ok(mb) => mb,
            Err(e) => {
                log::warn!("dossier {remote} ignoré : {e}");
                continue;
            }
        };
        let uidvalidity = mb.uid_validity.unwrap_or(0);
        if mb.exists == 0 {
            stats.removed_on_server += archive.mark_missing(folder_id, &HashSet::new())?;
            continue;
        }

        // État de tous les messages du dossier (léger : UID + drapeaux).
        let mut server: HashMap<u32, (bool, bool)> = HashMap::new();
        for f in session.uid_fetch("1:*", "(UID FLAGS)")?.iter() {
            if let Some(uid) = f.uid {
                let seen = f.flags().iter().any(|x| matches!(x, Flag::Seen));
                let flagged = f.flags().iter().any(|x| matches!(x, Flag::Flagged));
                server.insert(uid, (seen, flagged));
            }
        }
        let known = archive.known_remote_ids(folder_id)?;
        let rid = |uid: u32| format!("{uidvalidity}:{uid}");
        let present: HashSet<String> = server.keys().map(|u| rid(*u)).collect();

        for (uid, (seen, _)) in &server {
            if let Some((local_id, local_seen)) = known.get(&rid(*uid)) {
                if local_seen != seen {
                    archive.set_seen_local(*local_id, *seen)?;
                }
            }
        }

        let mut missing: Vec<u32> = server.keys().copied().filter(|u| !known.contains_key(&rid(*u))).collect();
        missing.sort_unstable_by(|a, b| b.cmp(a));
        let total = missing.len();
        progress(Progress { folder: &name, done: 0, total });
        let mut done = 0;
        for chunk in missing.chunks(25) {
            let set = chunk.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",");
            let fetched = session.uid_fetch(&set, "(UID FLAGS BODY.PEEK[])")?;
            for f in fetched.iter() {
                let (Some(uid), Some(body)) = (f.uid, f.body()) else { continue };
                let seen = f.flags().iter().any(|x| matches!(x, Flag::Seen));
                let flagged = f.flags().iter().any(|x| matches!(x, Flag::Flagged));
                if archive.save_message(account_email, account_id, folder_id, &rid(uid), body, seen, flagged)?.new {
                    stats.new_messages += 1;
                }
                done += 1;
            }
            progress(Progress { folder: &name, done, total });
        }
        stats.removed_on_server += archive.mark_missing(folder_id, &present)?;
    }
    let _ = session.logout();
    Ok(stats)
}

fn uid_of(remote_id: &str) -> Result<&str> {
    remote_id.split(':').nth(1).ok_or_else(|| anyhow!("identifiant IMAP invalide"))
}

pub fn set_seen(session: &mut Session, folder: &str, remote_id: &str, seen: bool) -> Result<()> {
    session.select(folder)?;
    let op = if seen { "+FLAGS.SILENT (\\Seen)" } else { "-FLAGS.SILENT (\\Seen)" };
    session.uid_store(uid_of(remote_id)?, op)?;
    Ok(())
}

/// Déplace vers la corbeille du serveur (ou supprime si on est déjà dans la corbeille).
pub fn delete(session: &mut Session, folder: &str, remote_id: &str, trash: Option<&str>) -> Result<()> {
    session.select(folder)?;
    let uid = uid_of(remote_id)?;
    match trash {
        Some(t) if t != folder => {
            if session.uid_mv(uid, t).is_err() {
                session.uid_copy(uid, t)?;
                session.uid_store(uid, "+FLAGS.SILENT (\\Deleted)")?;
                session.expunge()?;
            }
        }
        _ => {
            session.uid_store(uid, "+FLAGS.SILENT (\\Deleted)")?;
            session.expunge()?;
        }
    }
    Ok(())
}

pub fn append_sent(session: &mut Session, folder: &str, raw: &[u8]) -> Result<()> {
    session.append_with_flags(folder, raw, &[Flag::Seen])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf7() {
        assert_eq!(decode_modified_utf7("Envoy&AOk-s"), "Envoyés");
        assert_eq!(decode_modified_utf7("A&-B"), "A&B");
        assert_eq!(folder_role("INBOX", &[]), "inbox");
        assert_eq!(folder_role("[Gmail]/Sent Mail", &[NameAttribute::Custom("\\Sent".into())]), "sent");
    }
}
