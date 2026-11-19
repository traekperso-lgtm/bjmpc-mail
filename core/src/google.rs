//! Google : le courrier passe par IMAP/SMTP (XOAUTH2), l'agenda et les contacts
//! par les API Google, copiés dans l'index local pour une consultation hors ligne.

use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::account::{Security, ServerConf};
use crate::store::{Archive, Contact, Event};

pub fn imap_conf() -> ServerConf {
    ServerConf { host: "imap.gmail.com".into(), port: 993, security: Security::Tls, allow_invalid_certs: false }
}

pub fn smtp_conf() -> ServerConf {
    ServerConf { host: "smtp.gmail.com".into(), port: 465, security: Security::Tls, allow_invalid_certs: false }
}

fn get(c: &reqwest::blocking::Client, token: &str, url: &str, query: &[(&str, String)]) -> Result<Value> {
    let r = c.get(url).bearer_auth(token).query(query).send()?;
    if !r.status().is_success() {
        bail!("API Google {} : {}", r.status(), r.text().unwrap_or_default());
    }
    Ok(r.json()?)
}

fn parse_time(v: &Value) -> (i64, bool) {
    if let Some(dt) = v["dateTime"].as_str() {
        (chrono::DateTime::parse_from_rfc3339(dt).map(|d| d.timestamp()).unwrap_or(0), false)
    } else if let Some(d) = v["date"].as_str() {
        let ts = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .ok()
            .and_then(|n| n.and_hms_opt(0, 0, 0))
            .map(|n| n.and_utc().timestamp())
            .unwrap_or(0);
        (ts, true)
    } else {
        (0, false)
    }
}

/// Agenda principal : de 90 jours en arrière à un an en avant.
pub fn sync_calendar(archive: &Archive, account_id: &str, token: &str) -> Result<usize> {
    let c = reqwest::blocking::Client::builder().timeout(Duration::from_secs(60)).build()?;
    let now = chrono::Utc::now();
    let mut page: Option<String> = None;
    let mut out = vec![];
    loop {
        let mut q = vec![
            ("singleEvents", "true".to_string()),
            ("orderBy", "startTime".to_string()),
            ("maxResults", "2500".to_string()),
            ("timeMin", (now - chrono::Duration::days(90)).to_rfc3339()),
            ("timeMax", (now + chrono::Duration::days(365)).to_rfc3339()),
        ];
        if let Some(p) = &page {
            q.push(("pageToken", p.clone()));
        }
        let v = get(&c, token, "https://www.googleapis.com/calendar/v3/calendars/primary/events", &q)?;
        for e in v["items"].as_array().cloned().unwrap_or_default() {
            if e["status"].as_str() == Some("cancelled") {
                continue;
            }
            let (start, all_day) = parse_time(&e["start"]);
            let (end, _) = parse_time(&e["end"]);
            out.push((
                e["id"].as_str().unwrap_or_default().to_string(),
                Event {
                    id: 0,
                    account_id: account_id.to_string(),
                    title: e["summary"].as_str().unwrap_or("(sans titre)").to_string(),
                    location: e["location"].as_str().unwrap_or_default().to_string(),
                    description: e["description"].as_str().unwrap_or_default().to_string(),
                    start,
                    end,
                    all_day,
                },
            ));
        }
        page = v["nextPageToken"].as_str().map(str::to_string);
        if page.is_none() {
            break;
        }
    }
    archive.replace_events(account_id, &out)?;
    Ok(out.len())
}

pub fn sync_contacts(archive: &Archive, account_id: &str, token: &str) -> Result<usize> {
    let c = reqwest::blocking::Client::builder().timeout(Duration::from_secs(60)).build()?;
    let mut page: Option<String> = None;
    let mut out = vec![];
    loop {
        let mut q = vec![("personFields", "names,emailAddresses,phoneNumbers".to_string()), ("pageSize", "1000".to_string())];
        if let Some(p) = &page {
            q.push(("pageToken", p.clone()));
        }
        let v = get(&c, token, "https://people.googleapis.com/v1/people/me/connections", &q)?;
        for p in v["connections"].as_array().cloned().unwrap_or_default() {
            let list = |k: &str| -> Vec<String> {
                p[k].as_array().map(|a| a.iter().filter_map(|x| x["value"].as_str().map(str::to_string)).collect()).unwrap_or_default()
            };
            let emails = list("emailAddresses");
            let name = p["names"][0]["displayName"].as_str().map(str::to_string).or_else(|| emails.first().cloned()).unwrap_or_default();
            out.push((
                p["resourceName"].as_str().unwrap_or_default().to_string(),
                Contact { id: 0, account_id: account_id.to_string(), name, emails, phones: list("phoneNumbers") },
            ));
        }
        page = v["nextPageToken"].as_str().map(str::to_string);
        if page.is_none() {
            break;
        }
    }
    archive.replace_contacts(account_id, &out)?;
    Ok(out.len())
}
