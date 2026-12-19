//! Archive locale : un fichier .eml par message + index SQLite (FTS5).
//!
//! Arborescence :
//! ```text
//! <archive>/index.sqlite
//! <archive>/comptes/<email>/<dossier>/<AAAA-MM>/<AAAAMMJJ-HHMMSS>_<empreinte>.eml
//! ```
//! L'index peut être reconstruit à partir des seuls fichiers .eml.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::mime;

pub struct Archive {
    root: PathBuf,
    db: Mutex<Connection>,
}

#[derive(Serialize, Clone, Debug)]
pub struct FolderInfo {
    pub id: i64,
    pub account_id: String,
    pub remote_name: String,
    pub name: String,
    /// inbox, sent, drafts, trash, junk, archive ou "".
    pub role: String,
    pub unread: i64,
    pub total: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct MessageSummary {
    pub id: i64,
    pub account_id: String,
    pub folder_id: i64,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_text: String,
    pub date: i64,
    pub snippet: String,
    pub has_attachments: bool,
    pub seen: bool,
    pub flagged: bool,
    /// false = supprimé du serveur, conservé uniquement dans l'archive locale.
    pub on_server: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct MessageDetail {
    #[serde(flatten)]
    pub summary: MessageSummary,
    pub cc_text: String,
    pub message_id: String,
    pub references: String,
    pub reply_to: String,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<mime::AttachmentInfo>,
    /// Chemin du fichier .eml dans l'archive.
    pub path: String,
    pub folder_name: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ListQuery {
    pub account_id: Option<String>,
    pub folder_id: Option<i64>,
    /// Boîte de réception unifiée (tous les dossiers « inbox »).
    pub unified_inbox: bool,
    pub unread_only: bool,
    pub attachments_only: bool,
    /// Tout ce que contient l'archive, y compris ce qui a disparu des serveurs.
    pub whole_archive: bool,
    /// Uniquement les messages supprimés depuis BJMPC Mail (corbeille locale).
    pub local_trash: bool,
    pub search: Option<String>,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    pub id: i64,
    pub account_id: String,
    pub title: String,
    pub location: String,
    pub description: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Contact {
    pub id: i64,
    pub account_id: String,
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Draft {
    pub id: i64,
    pub updated: i64,
    pub data: serde_json::Value,
}

/// Résultat de l'enregistrement d'un message.
pub struct Saved {
    pub id: i64,
    pub new: bool,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS folders(
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  remote_name TEXT NOT NULL,
  name TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT '',
  state TEXT NOT NULL DEFAULT '{}',
  UNIQUE(account_id, remote_name)
);
CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  remote_id TEXT NOT NULL,
  path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  message_id TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  from_name TEXT NOT NULL DEFAULT '',
  from_addr TEXT NOT NULL DEFAULT '',
  to_text TEXT NOT NULL DEFAULT '',
  cc_text TEXT NOT NULL DEFAULT '',
  date INTEGER NOT NULL DEFAULT 0,
  size INTEGER NOT NULL DEFAULT 0,
  has_att INTEGER NOT NULL DEFAULT 0,
  seen INTEGER NOT NULL DEFAULT 0,
  flagged INTEGER NOT NULL DEFAULT 0,
  on_server INTEGER NOT NULL DEFAULT 1,
  local_trash INTEGER NOT NULL DEFAULT 0,
  snippet TEXT NOT NULL DEFAULT '',
  UNIQUE(folder_id, sha256)
);
CREATE INDEX IF NOT EXISTS messages_remote ON messages(folder_id, remote_id);
CREATE INDEX IF NOT EXISTS messages_date ON messages(date DESC);
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  subject, from_text, to_text, body,
  tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS events(
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  remote_id TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  location TEXT NOT NULL DEFAULT '',
  description TEXT NOT NULL DEFAULT '',
  start INTEGER NOT NULL,
  end INTEGER NOT NULL,
  all_day INTEGER NOT NULL DEFAULT 0,
  UNIQUE(account_id, remote_id)
);
CREATE TABLE IF NOT EXISTS contacts(
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  remote_id TEXT NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  emails TEXT NOT NULL DEFAULT '[]',
  phones TEXT NOT NULL DEFAULT '[]',
  UNIQUE(account_id, remote_id)
);
CREATE TABLE IF NOT EXISTS drafts(
  id INTEGER PRIMARY KEY,
  updated INTEGER NOT NULL,
  data TEXT NOT NULL
);
"#;

/// Nom de fichier/dossier sûr sur Windows comme sur Linux.
pub fn safe_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_end_matches('.').to_string();
    let upper = out.to_ascii_uppercase();
    if out.is_empty() || ["CON", "PRN", "AUX", "NUL", "COM1", "LPT1"].contains(&upper.as_str()) {
        out = format!("_{out}");
    }
    out.chars().take(80).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    let d = Sha256::digest(data);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// Transforme une saisie libre en requête FTS5 sûre : chaque mot devient "mot"*.
fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|w| w.replace('"', ""))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

fn row_summary(r: &rusqlite::Row) -> rusqlite::Result<MessageSummary> {
    Ok(MessageSummary {
        id: r.get("id")?,
        account_id: r.get("account_id")?,
        folder_id: r.get("folder_id")?,
        subject: r.get("subject")?,
        from_name: r.get("from_name")?,
        from_addr: r.get("from_addr")?,
        to_text: r.get("to_text")?,
        date: r.get("date")?,
        snippet: r.get("snippet")?,
        has_attachments: r.get::<_, i64>("has_att")? != 0,
        seen: r.get::<_, i64>("seen")? != 0,
        flagged: r.get::<_, i64>("flagged")? != 0,
        on_server: r.get::<_, i64>("on_server")? != 0,
    })
}

const SUMMARY_COLS: &str = "m.id, m.account_id, m.folder_id, m.subject, m.from_name, m.from_addr, m.to_text, m.date, m.snippet, m.has_att, m.seen, m.flagged, m.on_server";

impl Archive {
    pub fn open(root: &Path) -> Result<Archive> {
        std::fs::create_dir_all(root).with_context(|| format!("création du dossier d'archive {}", root.display()))?;
        let conn = Connection::open(root.join("index.sqlite"))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Archive { root: root.to_path_buf(), db: Mutex::new(conn) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------- dossiers ----------

    pub fn upsert_folder(&self, account_id: &str, remote_name: &str, name: &str, role: &str) -> Result<i64> {
        let db = self.db();
        db.execute(
            "INSERT INTO folders(account_id, remote_name, name, role) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id, remote_name) DO UPDATE SET name = excluded.name, role = excluded.role",
            params![account_id, remote_name, name, role],
        )?;
        Ok(db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND remote_name = ?2",
            params![account_id, remote_name],
            |r| r.get(0),
        )?)
    }

    pub fn folder(&self, id: i64) -> Result<FolderInfo> {
        self.folders_where("f.id = ?1", params![id])?
            .pop()
            .ok_or_else(|| anyhow!("dossier introuvable"))
    }

    pub fn folders(&self, account_id: &str) -> Result<Vec<FolderInfo>> {
        self.folders_where("f.account_id = ?1", params![account_id])
    }

    pub fn folder_by_role(&self, account_id: &str, role: &str) -> Result<Option<FolderInfo>> {
        Ok(self.folders_where("f.account_id = ?1 AND f.role = ?2", params![account_id, role])?.into_iter().next())
    }

    fn folders_where(&self, cond: &str, p: impl rusqlite::Params) -> Result<Vec<FolderInfo>> {
        let db = self.db();
        let sql = format!(
            "SELECT f.id, f.account_id, f.remote_name, f.name, f.role,
               (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND m.seen = 0 AND m.local_trash = 0) AS unread,
               (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND m.local_trash = 0) AS total
             FROM folders f WHERE {cond}
             ORDER BY CASE f.role WHEN 'inbox' THEN 0 WHEN 'drafts' THEN 1 WHEN 'sent' THEN 2 WHEN 'archive' THEN 3
                                  WHEN 'junk' THEN 5 WHEN 'trash' THEN 6 ELSE 4 END, f.name COLLATE NOCASE"
        );
        let mut st = db.prepare(&sql)?;
        let rows = st.query_map(p, |r| {
            Ok(FolderInfo {
                id: r.get(0)?,
                account_id: r.get(1)?,
                remote_name: r.get(2)?,
                name: r.get(3)?,
                role: r.get(4)?,
                unread: r.get(5)?,
                total: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn folder_state(&self, folder_id: i64) -> Result<serde_json::Value> {
        let s: String = self.db().query_row("SELECT state FROM folders WHERE id = ?1", [folder_id], |r| r.get(0))?;
        Ok(serde_json::from_str(&s).unwrap_or_else(|_| serde_json::json!({})))
    }

    pub fn set_folder_state(&self, folder_id: i64, state: &serde_json::Value) -> Result<()> {
        self.db().execute("UPDATE folders SET state = ?2 WHERE id = ?1", params![folder_id, state.to_string()])?;
        Ok(())
    }

    // ---------- messages ----------

    /// Identifiants distants déjà présents dans un dossier : remote_id -> (id local, lu).
    pub fn known_remote_ids(&self, folder_id: i64) -> Result<HashMap<String, (i64, bool)>> {
        let db = self.db();
        let mut st = db.prepare("SELECT remote_id, id, seen FROM messages WHERE folder_id = ?1")?;
        let rows = st.query_map([folder_id], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)? != 0))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Enregistre un message brut : fichier .eml + index. Idempotent (même contenu = même message).
    pub fn save_message(
        &self,
        account_email: &str,
        account_id: &str,
        folder_id: i64,
        remote_id: &str,
        raw: &[u8],
        seen: bool,
        flagged: bool,
    ) -> Result<Saved> {
        let sha = sha256_hex(raw);
        {
            let db = self.db();
            let existing: Option<i64> = db
                .query_row("SELECT id FROM messages WHERE folder_id = ?1 AND sha256 = ?2", params![folder_id, sha], |r| r.get(0))
                .optional()?;
            if let Some(id) = existing {
                db.execute(
                    "UPDATE messages SET remote_id = ?2, on_server = 1, seen = ?3, flagged = ?4 WHERE id = ?1",
                    params![id, remote_id, seen as i64, flagged as i64],
                )?;
                return Ok(Saved { id, new: false });
            }
        }

        let s = mime::summarize(raw);
        let folder_name: String = self.db().query_row("SELECT name FROM folders WHERE id = ?1", [folder_id], |r| r.get(0))?;
        let when = chrono::DateTime::from_timestamp(s.date, 0).unwrap_or_default();
        let rel: PathBuf = ["comptes", &safe_name(account_email), &safe_name(&folder_name), &when.format("%Y-%m").to_string()]
            .iter()
            .collect();
        let file_name = format!("{}_{}.eml", when.format("%Y%m%d-%H%M%S"), &sha[..12]);
        let dir = self.root.join(&rel);
        std::fs::create_dir_all(&dir)?;
        // Sérialiser la publication du fichier et le nettoyage des chemins partagés.
        let mut db = self.db();
        let full = dir.join(&file_name);
        if !full.exists() {
            let tmp = dir.join(format!(".{file_name}.tmp"));
            {
                use std::io::Write;
                let mut file = std::fs::File::create(&tmp)?;
                file.write_all(raw)?;
                file.sync_all()?;
            }
            std::fs::rename(&tmp, &full)?;
        }
        let rel_path = rel.join(&file_name).to_string_lossy().replace('\\', "/");
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO messages(account_id, folder_id, remote_id, path, sha256, message_id, subject, from_name, from_addr,
                to_text, cc_text, date, size, has_att, seen, flagged, snippet)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                account_id, folder_id, remote_id, rel_path, sha, s.message_id, s.subject, s.from_name, s.from_addr,
                s.to_text, s.cc_text, s.date, raw.len() as i64, s.has_attachments as i64, seen as i64, flagged as i64, s.snippet
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO messages_fts(rowid, subject, from_text, to_text, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, s.subject, format!("{} {}", s.from_name, s.from_addr), format!("{} {}", s.to_text, s.cc_text), s.search_body],
        )?;
        // Retirer la copie provisoire seulement après insertion du message et de son index.
        let mut obsolete = None;
        if !s.message_id.is_empty() && !remote_id.starts_with("local:") {
            let placeholder: Option<(i64, String)> = tx.query_row(
                "SELECT id, path FROM messages WHERE folder_id = ?1 AND message_id = ?2 AND remote_id LIKE 'local:%' ORDER BY id LIMIT 1",
                params![folder_id, s.message_id], |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            if let Some((old_id, old_path)) = placeholder {
                tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [old_id])?;
                tx.execute("DELETE FROM messages WHERE id = ?1", [old_id])?;
                let shared: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE path = ?1)", [&old_path], |r| r.get(0),
                )?;
                if !shared { obsolete = Some(old_path); }
            }
        }
        tx.commit()?;
        if let Some(path) = obsolete {
            let _ = std::fs::remove_file(self.root.join(path));
        }
        Ok(Saved { id, new: true })
    }

    pub fn set_seen_local(&self, id: i64, seen: bool) -> Result<()> {
        self.db().execute("UPDATE messages SET seen = ?2 WHERE id = ?1", params![id, seen as i64])?;
        Ok(())
    }

    pub fn set_local_trash(&self, id: i64, trash: bool) -> Result<()> {
        self.db().execute("UPDATE messages SET local_trash = ?2 WHERE id = ?1", params![id, trash as i64])?;
        Ok(())
    }

    pub fn set_on_server(&self, id: i64, on_server: bool) -> Result<()> {
        self.db().execute("UPDATE messages SET on_server = ?2 WHERE id = ?1", params![id, on_server as i64])?;
        Ok(())
    }

    /// Marque « supprimé du serveur » tout message du dossier absent de `present`.
    /// Le fichier .eml et l'entrée d'index sont conservés.
    pub fn mark_missing(&self, folder_id: i64, present: &HashSet<String>) -> Result<usize> {
        let known = self.known_remote_ids(folder_id)?;
        let mut db = self.db();
        let tx = db.transaction()?;
        let mut n = 0;
        for (remote, (id, _)) in known {
            if !present.contains(&remote) {
                n += tx.execute("UPDATE messages SET on_server = 0 WHERE id = ?1 AND on_server = 1", [id])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    pub fn mark_remote_missing(&self, folder_id: i64, remote_id: &str) -> Result<()> {
        self.db().execute(
            "UPDATE messages SET on_server = 0 WHERE folder_id = ?1 AND remote_id = ?2",
            params![folder_id, remote_id],
        )?;
        Ok(())
    }

    pub fn list_messages(&self, q: &ListQuery) -> Result<Vec<MessageSummary>> {
        let mut conds: Vec<String> = vec![];
        let mut args: Vec<rusqlite::types::Value> = vec![];
        let mut from = "messages m JOIN folders f ON f.id = m.folder_id".to_string();

        if q.local_trash {
            conds.push("m.local_trash = 1".into());
        } else if !q.whole_archive {
            conds.push("m.local_trash = 0".into());
        }
        if let Some(fid) = q.folder_id {
            conds.push(format!("m.folder_id = ?{}", args.len() + 1));
            args.push(fid.into());
        }
        if let Some(acc) = &q.account_id {
            conds.push(format!("m.account_id = ?{}", args.len() + 1));
            args.push(acc.clone().into());
        }
        if q.unified_inbox {
            conds.push("f.role = 'inbox'".into());
        }
        if q.unread_only {
            conds.push("m.seen = 0".into());
        }
        if q.attachments_only {
            conds.push("m.has_att = 1".into());
        }
        if let Some(fq) = q.search.as_deref().and_then(fts_query) {
            from.push_str(" JOIN messages_fts ON messages_fts.rowid = m.id");
            conds.push(format!("messages_fts MATCH ?{}", args.len() + 1));
            args.push(fq.into());
        }
        let where_ = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
        let limit = if q.limit <= 0 { 200 } else { q.limit.min(2000) };
        let sql = format!("SELECT {SUMMARY_COLS} FROM {from} {where_} ORDER BY m.date DESC LIMIT {limit} OFFSET {}", q.offset.max(0));
        let db = self.db();
        let mut st = db.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args), row_summary)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn count_unread_inbox(&self) -> Result<i64> {
        Ok(self.db().query_row(
            "SELECT COUNT(*) FROM messages m JOIN folders f ON f.id = m.folder_id WHERE f.role = 'inbox' AND m.seen = 0 AND m.local_trash = 0",
            [],
            |r| r.get(0),
        )?)
    }

    /// (account_id, folder_id, remote_id, chemin absolu)
    pub fn locate(&self, id: i64) -> Result<(String, i64, String, PathBuf)> {
        let (acc, fid, rid, path): (String, i64, String, String) = self
            .db()
            .query_row("SELECT account_id, folder_id, remote_id, path FROM messages WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?
            .ok_or_else(|| anyhow!("message introuvable"))?;
        Ok((acc, fid, rid, self.root.join(path)))
    }

    pub fn raw(&self, id: i64) -> Result<Vec<u8>> {
        let (_, _, _, path) = self.locate(id)?;
        std::fs::read(&path).with_context(|| format!("fichier absent de l'archive : {}", path.display()))
    }

    pub fn message(&self, id: i64) -> Result<MessageDetail> {
        let (summary, cc_text, message_id, path, folder_name) = self.db().query_row(
            &format!("SELECT {SUMMARY_COLS}, m.cc_text, m.message_id, m.path, f.name AS folder_name FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ?1"),
            [id],
            |r| Ok((row_summary(r)?, r.get::<_, String>("cc_text")?, r.get::<_, String>("message_id")?, r.get::<_, String>("path")?, r.get::<_, String>("folder_name")?)),
        )?;
        let raw = std::fs::read(self.root.join(&path))
            .with_context(|| format!("lecture impossible dans l’archive : {path}"))?;
        let b = mime::body(&raw);
        Ok(MessageDetail {
            summary,
            cc_text,
            message_id,
            references: b.references,
            reply_to: b.reply_to,
            text: b.text,
            html: b.html,
            attachments: b.attachments,
            path: self.root.join(&path).to_string_lossy().to_string(),
            folder_name,
        })
    }

    /// Supprime d'un compte toute trace locale (index + fichiers).
    pub fn forget_account(&self, account_id: &str, account_email: &str) -> Result<()> {
        {
            let mut db = self.db();
            let tx = db.transaction()?;
            tx.execute("DELETE FROM messages_fts WHERE rowid IN (SELECT id FROM messages WHERE account_id = ?1)", [account_id])?;
            tx.execute("DELETE FROM messages WHERE account_id = ?1", [account_id])?;
            tx.execute("DELETE FROM folders WHERE account_id = ?1", [account_id])?;
            tx.execute("DELETE FROM events WHERE account_id = ?1", [account_id])?;
            tx.execute("DELETE FROM contacts WHERE account_id = ?1", [account_id])?;
            tx.commit()?;
        }
        let dir = self.root.join("comptes").join(safe_name(account_email));
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    // ---------- agenda / contacts ----------

    pub fn replace_events(&self, account_id: &str, events: &[(String, Event)]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM events WHERE account_id = ?1", [account_id])?;
        for (rid, e) in events {
            tx.execute(
                "INSERT OR REPLACE INTO events(account_id, remote_id, title, location, description, start, end, all_day) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![account_id, rid, e.title, e.location, e.description, e.start, e.end, e.all_day as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn events(&self, from: i64, to: i64) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT id, account_id, title, location, description, start, end, all_day FROM events WHERE end >= ?1 AND start <= ?2 ORDER BY start",
        )?;
        let rows = st.query_map(params![from, to], |r| {
            Ok(Event {
                id: r.get(0)?,
                account_id: r.get(1)?,
                title: r.get(2)?,
                location: r.get(3)?,
                description: r.get(4)?,
                start: r.get(5)?,
                end: r.get(6)?,
                all_day: r.get::<_, i64>(7)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn replace_contacts(&self, account_id: &str, contacts: &[(String, Contact)]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM contacts WHERE account_id = ?1", [account_id])?;
        for (rid, c) in contacts {
            tx.execute(
                "INSERT OR REPLACE INTO contacts(account_id, remote_id, name, emails, phones) VALUES (?1,?2,?3,?4,?5)",
                params![account_id, rid, c.name, serde_json::to_string(&c.emails)?, serde_json::to_string(&c.phones)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Contacts de l'agenda + adresses déjà rencontrées dans les messages (autocomplétion).
    pub fn contacts(&self, search: &str) -> Result<Vec<Contact>> {
        let like = format!("%{}%", search.replace('%', ""));
        let db = self.db();
        let mut st = db.prepare(
            "SELECT id, account_id, name, emails, phones FROM contacts WHERE name LIKE ?1 OR emails LIKE ?1 ORDER BY name COLLATE NOCASE LIMIT 500",
        )?;
        let mut out: Vec<Contact> = st
            .query_map([&like], |r| {
                Ok(Contact {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    name: r.get(2)?,
                    emails: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    phones: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if !search.is_empty() {
            let mut seen: HashSet<String> = out.iter().flat_map(|c| c.emails.iter().map(|e| e.to_lowercase())).collect();
            let mut st = db.prepare(
                "SELECT from_name, from_addr FROM messages WHERE from_addr != '' AND (from_name LIKE ?1 OR from_addr LIKE ?1)
                 GROUP BY lower(from_addr) ORDER BY MAX(date) DESC LIMIT 20",
            )?;
            for row in st.query_map([&like], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                let (name, addr) = row?;
                if seen.insert(addr.to_lowercase()) {
                    out.push(Contact { id: 0, account_id: String::new(), name, emails: vec![addr], phones: vec![] });
                }
            }
        }
        Ok(out)
    }

    // ---------- brouillons ----------

    pub fn save_draft(&self, id: Option<i64>, data: &serde_json::Value) -> Result<i64> {
        let now = chrono::Utc::now().timestamp();
        let db = self.db();
        match id {
            Some(id) if id > 0 => {
                db.execute("UPDATE drafts SET data = ?2, updated = ?3 WHERE id = ?1", params![id, data.to_string(), now])?;
                Ok(id)
            }
            _ => {
                db.execute("INSERT INTO drafts(data, updated) VALUES (?1, ?2)", params![data.to_string(), now])?;
                Ok(db.last_insert_rowid())
            }
        }
    }

    pub fn drafts(&self) -> Result<Vec<Draft>> {
        let db = self.db();
        let mut st = db.prepare("SELECT id, updated, data FROM drafts ORDER BY updated DESC")?;
        let rows = st.query_map([], |r| {
            Ok(Draft { id: r.get(0)?, updated: r.get(1)?, data: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default() })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_draft(&self, id: i64) -> Result<()> {
        self.db().execute("DELETE FROM drafts WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eml(subject: &str, body: &str) -> Vec<u8> {
        format!("From: Test <t@exemple.fr>\r\nTo: ben@exemple.fr\r\nSubject: {subject}\r\nDate: Wed, 18 Nov 2026 10:00:00 +0000\r\nMessage-ID: <{subject}@x>\r\n\r\n{body}\r\n").into_bytes()
    }

    #[test]
    fn save_list_search_and_keep_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let a = Archive::open(dir.path()).unwrap();
        let inbox = a.upsert_folder("acc1", "INBOX", "Boîte de réception", "inbox").unwrap();
        let s1 = a.save_message("ben@exemple.fr", "acc1", inbox, "1:1", &eml("Devis SSD", "remplacement du disque"), false, false).unwrap();
        assert!(s1.new);
        // même contenu => pas de doublon
        assert!(!a.save_message("ben@exemple.fr", "acc1", inbox, "1:1", &eml("Devis SSD", "remplacement du disque"), false, false).unwrap().new);
        a.save_message("ben@exemple.fr", "acc1", inbox, "1:2", &eml("Facture", "électricité novembre"), true, false).unwrap();

        let all = a.list_messages(&ListQuery { unified_inbox: true, ..Default::default() }).unwrap();
        assert_eq!(all.len(), 2);
        let unread = a.list_messages(&ListQuery { unread_only: true, ..Default::default() }).unwrap();
        assert_eq!(unread.len(), 1);
        // recherche sans accents, par préfixe
        let found = a.list_messages(&ListQuery { search: Some("electri".into()), ..Default::default() }).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].subject, "Facture");

        // le serveur n'a plus que 1:2 -> 1:1 reste en local, marqué « hors serveur »
        let present: HashSet<String> = ["1:2".to_string()].into();
        assert_eq!(a.mark_missing(inbox, &present).unwrap(), 1);
        let d = a.message(s1.id).unwrap();
        assert!(!d.summary.on_server);
        assert!(Path::new(&d.path).exists());
        assert_eq!(d.text.as_deref().map(str::trim), Some("remplacement du disque"));
        assert_eq!(a.folders("acc1").unwrap()[0].unread, 1);
    }

    #[test]
    fn sent_copy_survives_failed_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let a = Archive::open(dir.path()).unwrap();
        let f = a.upsert_folder("acc", "Sent", "Sent", "sent").unwrap();
        let local = eml("Unique", "texte local");
        let remote = eml("Unique", "texte serveur");
        let old = a.save_message("a@b.fr", "acc", f, "local:1", &local, true, false).unwrap();
        a.db().execute_batch("CREATE TEMP TRIGGER fail_delete BEFORE DELETE ON messages
            BEGIN SELECT RAISE(ABORT, 'simulation'); END;").unwrap();
        assert!(a.save_message("a@b.fr", "acc", f, "1:2", &remote, true, false).is_err());
        assert_eq!(a.raw(old.id).unwrap(), local);
        assert_eq!(a.known_remote_ids(f).unwrap().len(), 1);
        a.db().execute_batch("DROP TRIGGER fail_delete").unwrap();
        let new = a.save_message("a@b.fr", "acc", f, "1:2", &remote, true, false).unwrap();
        assert_eq!(a.raw(new.id).unwrap(), remote);
        assert_eq!(a.known_remote_ids(f).unwrap().len(), 1);
        assert!(a.locate(old.id).is_err());
        std::fs::remove_file(a.locate(new.id).unwrap().3).unwrap();
        assert!(a.message(new.id).is_err());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("[Gmail]/Envoyés"), "[Gmail]_Envoyés");
        assert_eq!(safe_name("CON"), "_CON");
    }
}
