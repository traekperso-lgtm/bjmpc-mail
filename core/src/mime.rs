//! Lecture des messages .eml (MIME) : en-têtes, corps, pièces jointes.

use base64::Engine as _;
use mail_parser::{Address, Message, MessageParser, MimeHeaders};
use serde::Serialize;

/// Ce que l'index retient d'un message.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub message_id: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_text: String,
    pub cc_text: String,
    /// Horodatage Unix (secondes).
    pub date: i64,
    pub has_attachments: bool,
    pub snippet: String,
    /// Texte brut pour la recherche plein texte.
    pub search_body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentInfo {
    pub index: usize,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Body {
    pub text: Option<String>,
    /// HTML avec les images intégrées (cid:) converties en data: URI.
    pub html: Option<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub references: String,
    pub reply_to: String,
}

fn parse(raw: &[u8]) -> Option<Message<'_>> {
    MessageParser::default().parse(raw)
}

/// Corps texte brut (partie text/plain), sans emprunt prolongé du message.
fn plain_text(m: &Message) -> Option<String> {
    m.text_bodies()
        .find(|p| p.is_content_type("text", "plain") || p.content_type().is_none())
        .and_then(|p| p.text_contents())
        .map(str::to_string)
}

/// Corps HTML (partie text/html), s'il existe.
fn html_text(m: &Message) -> Option<String> {
    m.html_bodies()
        .find(|p| p.is_content_type("text", "html"))
        .and_then(|p| p.text_contents())
        .map(str::to_string)
}

fn addr_list(a: Option<&Address>) -> String {
    let Some(a) = a else { return String::new() };
    a.iter()
        .map(|x| match (x.name(), x.address()) {
            (Some(n), Some(e)) if !n.is_empty() => format!("{n} <{e}>"),
            (_, Some(e)) => e.to_string(),
            (Some(n), None) => n.to_string(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Suppression grossière des balises HTML, pour l'index et l'aperçu.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // sauter <style>…</style> et <script>…</script>
            for tag in ["style", "script", "head"] {
                if lower[i..].starts_with(&format!("<{tag}")) {
                    if let Some(end) = lower[i..].find(&format!("</{tag}>")) {
                        i += end + tag.len() + 3;
                    }
                }
            }
            if i >= bytes.len() {
                break;
            }
            if let Some(end) = html[i..].find('>') {
                let t = &lower[i..i + end];
                if t.starts_with("<br") || t.starts_with("<p") || t.starts_with("</p") || t.starts_with("<div") || t.starts_with("</div") || t.starts_with("<tr") {
                    out.push('\n');
                }
                i += end + 1;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn collapse_ws(s: &str, max: usize) -> String {
    let mut out = String::new();
    for w in s.split_whitespace() {
        if out.len() + w.len() + 1 > max {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

pub fn summarize(raw: &[u8]) -> Summary {
    let Some(m) = parse(raw) else {
        return Summary { subject: "(message illisible)".into(), ..Default::default() };
    };
    let from = m.from().and_then(|a| a.first());
    let text = plain_text(&m).or_else(|| html_text(&m).map(|h| html_to_text(&h))).unwrap_or_default();
    let mut search_body = text.clone();
    search_body.truncate(search_body.floor_char_boundary_compat(100_000));
    let has_attachments = m.attachments().any(|p| p.content_id().is_none() || p.attachment_name().is_some());
    let summary = Summary {
        message_id: m.message_id().unwrap_or_default().to_string(),
        subject: m.subject().unwrap_or("(sans objet)").to_string(),
        from_name: from.and_then(|f| f.name()).unwrap_or_default().to_string(),
        from_addr: from.and_then(|f| f.address()).unwrap_or_default().to_string(),
        to_text: addr_list(m.to()),
        cc_text: addr_list(m.cc()),
        date: m.date().map(|d| d.to_timestamp()).unwrap_or(0),
        has_attachments,
        snippet: collapse_ws(&text, 200),
        search_body,
    };
    summary
}

pub fn body(raw: &[u8]) -> Body {
    let Some(m) = parse(raw) else { return Body::default() };
    let attachments = m
        .attachments()
        .enumerate()
        .map(|(index, p)| AttachmentInfo {
            index,
            name: p.attachment_name().map(str::to_string).unwrap_or_else(|| format!("piece-jointe-{}", index + 1)),
            mime: p
                .content_type()
                .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
                .unwrap_or_else(|| "application/octet-stream".into()),
            size: p.contents().len(),
        })
        .collect();

    let html = html_text(&m).map(|mut h| {
        // images intégrées : cid:xxx -> data:image/...;base64,...
        for p in m.attachments() {
            if let Some(cid) = p.content_id() {
                let cid = cid.trim_matches(|c| c == '<' || c == '>');
                let mime = p
                    .content_type()
                    .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
                    .unwrap_or_else(|| "application/octet-stream".into());
                let data = base64::engine::general_purpose::STANDARD.encode(p.contents());
                h = h.replace(&format!("cid:{cid}"), &format!("data:{mime};base64,{data}"));
            }
        }
        h
    });
    // Pour un message HTML seul, on dérive un texte (utile pour citer dans une réponse).
    let text = plain_text(&m).or_else(|| html.as_deref().map(html_to_text));

    let references = {
        let mut r = m.references().as_text_list().map(|l| l.iter().map(|s| format!("<{s}>")).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if r.is_empty() {
            r = m.references().as_text().map(|s| format!("<{s}>")).unwrap_or_default();
        }
        r
    };
    Body {
        text,
        html,
        attachments,
        references,
        reply_to: addr_list(m.reply_to()),
    }
}

/// Contenu brut de la pièce jointe n° `index` : (nom, type MIME, octets).
pub fn attachment(raw: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    let m = parse(raw)?;
    let p = m.attachments().nth(index)?;
    let name = p.attachment_name().map(str::to_string).unwrap_or_else(|| format!("piece-jointe-{}", index + 1));
    Some((name, p.contents().to_vec()))
}

trait FloorBoundary {
    fn floor_char_boundary_compat(&self, i: usize) -> usize;
}
impl FloorBoundary for String {
    fn floor_char_boundary_compat(&self, mut i: usize) -> usize {
        if i >= self.len() {
            return self.len();
        }
        while !self.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"From: Marie Dubois <marie@exemple.fr>\r\nTo: ben@outlook.fr\r\nSubject: =?utf-8?q?PC_tr=C3=A8s_lent?=\r\nDate: Thu, 19 Nov 2026 09:42:00 +0100\r\nMessage-ID: <abc@exemple.fr>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nBonjour, mon PC est tr\xc3\xa8s lent.\r\n--b\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"capture.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";

    #[test]
    fn summary_and_attachments() {
        let s = summarize(SAMPLE);
        assert_eq!(s.subject, "PC très lent");
        assert_eq!(s.from_name, "Marie Dubois");
        assert_eq!(s.from_addr, "marie@exemple.fr");
        assert!(s.has_attachments);
        assert!(s.snippet.contains("très lent"));
        let b = body(SAMPLE);
        assert_eq!(b.attachments.len(), 1);
        assert_eq!(b.attachments[0].name, "capture.png");
        let (name, data) = attachment(SAMPLE, 0).unwrap();
        assert_eq!(name, "capture.png");
        assert_eq!(&data[..4], b"\x89PNG");
    }

    #[test]
    fn strip_html() {
        let t = html_to_text("<html><head><style>p{}</style></head><body><p>Salut&nbsp;Ben</p><br>ok</body></html>");
        assert!(t.contains("Salut Ben"));
        assert!(!t.contains("p{}"));
    }
}
