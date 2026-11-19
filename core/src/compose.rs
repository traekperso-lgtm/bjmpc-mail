//! Construction des messages sortants (MIME), communs à SMTP et Graph.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::Message;
use serde::Deserialize;

use crate::account::Account;

#[derive(Deserialize, Clone, Debug)]
pub struct OutgoingAttachment {
    pub path: PathBuf,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Outgoing {
    pub account_id: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub in_reply_to: String,
    pub references: String,
    pub attachments: Vec<OutgoingAttachment>,
    /// Message de l'archive à joindre (transfert) : ses pièces jointes sont reprises.
    pub forward_of: Option<i64>,
}

/// « a@x.fr, Nom <b@y.fr>; c@z.fr » -> liste d'adresses.
pub fn parse_addresses(s: &str) -> Result<Vec<Mailbox>> {
    s.split([',', ';'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| x.parse::<Mailbox>().map_err(|e| anyhow!("adresse invalide « {x} » : {e}")))
        .collect()
}

pub fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "eml" => "message/rfc822",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// Construit le message. `extra` = pièces jointes déjà en mémoire (transfert).
/// `keep_bcc` : garder l'en-tête Cci dans le MIME (requis par Graph, interdit en SMTP).
pub fn build(account: &Account, out: &Outgoing, extra: Vec<(String, Vec<u8>)>, keep_bcc: bool) -> Result<Message> {
    let from: Mailbox = format!("{} <{}>", account.display_name, account.email)
        .parse()
        .or_else(|_| account.email.parse())
        .map_err(|e| anyhow!("adresse d'expéditeur invalide : {e}"))?;
    let to = parse_addresses(&out.to)?;
    let cc = parse_addresses(&out.cc)?;
    let bcc = parse_addresses(&out.bcc)?;
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err(anyhow!("aucun destinataire"));
    }
    let mut b = Message::builder().from(from).subject(out.subject.clone()).date_now();
    for m in to {
        b = b.to(m);
    }
    for m in cc {
        b = b.cc(m);
    }
    for m in bcc {
        b = b.bcc(m);
    }
    if !out.in_reply_to.is_empty() {
        b = b.in_reply_to(out.in_reply_to.clone());
    }
    if !out.references.is_empty() {
        b = b.references(out.references.clone());
    }
    if keep_bcc {
        b = b.keep_bcc();
    }
    let domain = account.email.rsplit('@').next().unwrap_or("bjmpc.local");
    b = b.message_id(Some(format!("<{}@{}>", uuid::Uuid::new_v4(), domain)));

    let text = SinglePart::plain(out.body.clone());
    let mut files: Vec<(String, Vec<u8>)> = extra;
    for a in &out.attachments {
        let data = std::fs::read(&a.path).with_context(|| format!("lecture de la pièce jointe {}", a.path.display()))?;
        let name = a.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "fichier".into());
        files.push((name, data));
    }
    let msg = if files.is_empty() {
        b.singlepart(text)?
    } else {
        let mut mp = MultiPart::mixed().singlepart(text);
        for (name, data) in files {
            let ct = ContentType::parse(guess_mime(&name)).unwrap_or(ContentType::parse("application/octet-stream").unwrap());
            mp = mp.singlepart(Attachment::new(name).body(data, ct));
        }
        b.multipart(mp)?
    };
    Ok(msg)
}
