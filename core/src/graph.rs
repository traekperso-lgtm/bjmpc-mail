//! Microsoft Graph (outlook.fr, hotmail.com, live.fr, Microsoft 365).
//! Chaque message est récupéré au format MIME brut (/$value) puis archivé en .eml.

use std::time::Duration;

use anyhow::{bail, Result};
use base64::Engine as _;
use serde_json::{json, Value};

use crate::store::Archive;

const BASE: &str = "https://graph.microsoft.com/v1.0";

fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder().timeout(Duration::from_secs(120)).build()?)
}

fn get_json(c: &reqwest::blocking::Client, token: &str, url: &str) -> Result<Value> {
    let r = c.get(url).bearer_auth(token).header("Prefer", "odata.maxpagesize=100").send()?;
    let st = r.status();
    if !st.is_success() {
        bail!("Microsoft Graph {st} : {}", r.text().unwrap_or_default());
    }
    Ok(r.json()?)
}

/// (nom affiché, adresse e-mail) du compte connecté.
pub fn me(token: &str) -> Result<(String, String)> {
    let v = get_json(&http()?, token, &format!("{BASE}/me"))?;
    let name = v["displayName"].as_str().unwrap_or_default().to_string();
    let email = v["mail"].as_str().or(v["userPrincipalName"].as_str()).unwrap_or_default().to_string();
    Ok((name, email))
}

fn role_label(role: &str) -> &'static str {
    match role {
        "inbox" => "Boîte de réception",
        "sent" => "Envoyés",
        "drafts" => "Brouillons",
        "trash" => "Corbeille",
        "junk" => "Indésirables",
        "archive" => "Archives",
        _ => "",
    }
}

/// Synchronise tous les dossiers (y compris sous-dossiers) via les requêtes « delta » :
/// la première fois tout l'historique, ensuite seulement les changements.
pub fn sync(
    archive: &Archive,
    account_id: &str,
    account_email: &str,
    token: &str,
    progress: &dyn Fn(&str, usize, usize),
) -> Result<usize> {
    let c = http()?;
    // Dossiers spéciaux, pour connaître leur rôle.
    let mut roles = std::collections::HashMap::new();
    for (wk, role) in [("inbox", "inbox"), ("sentitems", "sent"), ("drafts", "drafts"), ("deleteditems", "trash"), ("junkemail", "junk"), ("archive", "archive")] {
        if let Ok(v) = get_json(&c, token, &format!("{BASE}/me/mailFolders/{wk}?$select=id")) {
            if let Some(id) = v["id"].as_str() {
                roles.insert(id.to_string(), role);
            }
        }
    }
    // Arborescence complète.
    let mut folders: Vec<(String, String)> = vec![];
    let mut queue: Vec<(String, String)> = vec![(format!("{BASE}/me/mailFolders?$top=100&includeHiddenFolders=false"), String::new())];
    while let Some((url, prefix)) = queue.pop() {
        let v = get_json(&c, token, &url)?;
        for f in v["value"].as_array().cloned().unwrap_or_default() {
            let id = f["id"].as_str().unwrap_or_default().to_string();
            let name = f["displayName"].as_str().unwrap_or_default().to_string();
            let full = if prefix.is_empty() { name } else { format!("{prefix} › {name}") };
            if f["childFolderCount"].as_i64().unwrap_or(0) > 0 {
                queue.push((format!("{BASE}/me/mailFolders/{id}/childFolders?$top=100"), full.clone()));
            }
            folders.push((id, full));
        }
        if let Some(next) = v["@odata.nextLink"].as_str() {
            queue.push((next.to_string(), prefix));
        }
    }

    let mut new = 0;
    for (fid_remote, name) in folders {
        let role = roles.get(&fid_remote).copied().unwrap_or("");
        let display = if role.is_empty() { name.clone() } else { role_label(role).to_string() };
        let folder_id = archive.upsert_folder(account_id, &fid_remote, &display, role)?;
        let mut state = archive.folder_state(folder_id)?;
        let mut url = state["delta"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{BASE}/me/mailFolders/{fid_remote}/messages/delta?$select=id,isRead,flag"));
        let known = archive.known_remote_ids(folder_id)?;
        let mut done = 0;
        loop {
            let v = match get_json(&c, token, &url) {
                Ok(v) => v,
                Err(e) if state["delta"].is_string() && e.to_string().contains("410") => {
                    // jeton delta expiré : on repart de zéro (les doublons sont évités par l'empreinte)
                    state["delta"] = Value::Null;
                    url = format!("{BASE}/me/mailFolders/{fid_remote}/messages/delta?$select=id,isRead,flag");
                    continue;
                }
                Err(e) => return Err(e),
            };
            let items = v["value"].as_array().cloned().unwrap_or_default();
            for m in &items {
                let id = m["id"].as_str().unwrap_or_default();
                if m.get("@removed").is_some() {
                    archive.mark_remote_missing(folder_id, id)?;
                    continue;
                }
                let seen = m["isRead"].as_bool().unwrap_or(false);
                let flagged = m["flag"]["flagStatus"].as_str() == Some("flagged");
                if let Some((local, local_seen)) = known.get(id) {
                    if *local_seen != seen {
                        archive.set_seen_local(*local, seen)?;
                    }
                    continue;
                }
                let r = c.get(format!("{BASE}/me/messages/{id}/$value")).bearer_auth(token).send()?;
                if !r.status().is_success() {
                    log::warn!("message Graph {id} ignoré : {}", r.status());
                    continue;
                }
                let raw = r.bytes()?;
                if archive.save_message(account_email, account_id, folder_id, id, &raw, seen, flagged)?.new {
                    new += 1;
                }
                done += 1;
                progress(&display, done, 0);
            }
            if let Some(next) = v["@odata.nextLink"].as_str() {
                url = next.to_string();
            } else {
                if let Some(d) = v["@odata.deltaLink"].as_str() {
                    state["delta"] = Value::String(d.to_string());
                    archive.set_folder_state(folder_id, &state)?;
                }
                break;
            }
        }
    }
    Ok(new)
}

/// Envoi d'un message MIME complet ; Outlook le range lui-même dans « Éléments envoyés ».
pub fn send_mime(token: &str, raw: &[u8]) -> Result<()> {
    let body = base64::engine::general_purpose::STANDARD.encode(raw);
    let r = http()?
        .post(format!("{BASE}/me/sendMail"))
        .bearer_auth(token)
        .header("Content-Type", "text/plain")
        .body(body)
        .send()?;
    if !r.status().is_success() {
        bail!("envoi refusé par Microsoft ({}) : {}", r.status(), r.text().unwrap_or_default());
    }
    Ok(())
}

pub fn set_read(token: &str, id: &str, read: bool) -> Result<()> {
    let r = http()?.patch(format!("{BASE}/me/messages/{id}")).bearer_auth(token).json(&json!({ "isRead": read })).send()?;
    if !r.status().is_success() {
        bail!("Microsoft Graph {} : {}", r.status(), r.text().unwrap_or_default());
    }
    Ok(())
}

pub fn move_to_trash(token: &str, id: &str) -> Result<()> {
    let r = http()?
        .post(format!("{BASE}/me/messages/{id}/move"))
        .bearer_auth(token)
        .json(&json!({ "destinationId": "deleteditems" }))
        .send()?;
    if !r.status().is_success() {
        bail!("Microsoft Graph {} : {}", r.status(), r.text().unwrap_or_default());
    }
    Ok(())
}
