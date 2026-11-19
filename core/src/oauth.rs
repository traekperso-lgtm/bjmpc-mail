//! OAuth2 « application de bureau » : code d'autorisation + PKCE, retour sur
//! une adresse locale (http://localhost:<port>) ouverte le temps de la connexion.
//! Aucun mot de passe Microsoft ou Google ne transite par BJMPC Mail.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use rand::{distributions::Alphanumeric, Rng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Provider {
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub scopes: Vec<&'static str>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub extra: Vec<(&'static str, &'static str)>,
    /// "localhost" (Microsoft) ou "127.0.0.1" (Google).
    pub redirect_host: &'static str,
}

impl Provider {
    /// Comptes Microsoft personnels (outlook.fr, hotmail…) et professionnels, via Microsoft Graph.
    pub fn microsoft(client_id: &str) -> Provider {
        Provider {
            auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            scopes: vec![
                "offline_access",
                "https://graph.microsoft.com/User.Read",
                "https://graph.microsoft.com/Mail.ReadWrite",
                "https://graph.microsoft.com/Mail.Send",
            ],
            client_id: client_id.to_string(),
            client_secret: None,
            extra: vec![("prompt", "select_account")],
            redirect_host: "localhost",
        }
    }

    /// Gmail (IMAP/SMTP XOAUTH2) + agenda et contacts en lecture.
    pub fn google(client_id: &str, client_secret: &str) -> Provider {
        Provider {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
            token_url: "https://oauth2.googleapis.com/token",
            scopes: vec![
                "https://mail.google.com/",
                "https://www.googleapis.com/auth/calendar.readonly",
                "https://www.googleapis.com/auth/contacts.readonly",
                "openid",
                "email",
                "profile",
            ],
            client_id: client_id.to_string(),
            client_secret: Some(client_secret.to_string()).filter(|s| !s.is_empty()),
            extra: vec![("access_type", "offline"), ("prompt", "consent")],
            redirect_host: "127.0.0.1",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Horodatage Unix d'expiration du jeton d'accès.
    pub expires_at: i64,
    #[serde(default)]
    pub id_token: Option<String>,
}

impl Tokens {
    pub fn expired(&self) -> bool {
        chrono::Utc::now().timestamp() > self.expires_at - 120
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    id_token: Option<String>,
}

fn b64url(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn random(n: usize) -> String {
    rand::thread_rng().sample_iter(&Alphanumeric).take(n).map(char::from).collect()
}

fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder().timeout(Duration::from_secs(60)).build()?)
}

fn token_request(p: &Provider, form: &[(&str, &str)]) -> Result<TokenResponse> {
    let mut form: Vec<(&str, &str)> = form.to_vec();
    form.push(("client_id", &p.client_id));
    if let Some(s) = &p.client_secret {
        form.push(("client_secret", s));
    }
    let resp = http()?.post(p.token_url).form(&form).send()?;
    let status = resp.status();
    let body = resp.text()?;
    if !status.is_success() {
        bail!("le fournisseur a refusé le jeton ({status}) : {body}");
    }
    serde_json::from_str(&body).context("réponse de jeton illisible")
}

/// Lance la connexion dans le navigateur et attend le retour (5 minutes maximum).
pub fn authorize(p: &Provider, login_hint: &str, open_url: &dyn Fn(&str) -> Result<()>) -> Result<Tokens> {
    if p.client_id.trim().is_empty() {
        bail!("identifiant d'application OAuth manquant : renseignez-le dans Paramètres › Applications OAuth (voir le README)");
    }
    let listener = TcpListener::bind("127.0.0.1:0").context("ouverture du port local de retour OAuth")?;
    let port = listener.local_addr()?.port();
    let redirect = format!("http://{}:{port}", p.redirect_host);
    let verifier = random(64);
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let state = random(24);

    let mut url = url::Url::parse(p.auth_url)?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", &p.client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect)
            .append_pair("scope", &p.scopes.join(" "))
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state);
        if !login_hint.is_empty() {
            q.append_pair("login_hint", login_hint);
        }
        for (k, v) in &p.extra {
            q.append_pair(k, v);
        }
    }
    open_url(url.as_str())?;

    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if Instant::now() > deadline {
            bail!("connexion annulée : aucune réponse du navigateur en 5 minutes");
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("/");
        let u = url::Url::parse(&format!("http://localhost{path}"))?;
        let get = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.to_string());
        let (code, err) = (get("code"), get("error_description").or_else(|| get("error")));
        if code.is_none() && err.is_none() {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        }
        let ok = code.is_some() && get("state").as_deref() == Some(state.as_str());
        let msg = if ok {
            "Connexion réussie. Vous pouvez fermer cet onglet et revenir à BJMPC Mail."
        } else {
            "La connexion a échoué. Revenez à BJMPC Mail pour réessayer."
        };
        let html = format!(
            "<!doctype html><html lang=\"fr\"><meta charset=\"utf-8\"><title>BJMPC Mail</title><body style=\"font-family:Segoe UI,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;height:90vh;background:#f3f3f3\"><div style=\"background:#fff;padding:32px 40px;border-radius:8px;border:1px solid #e1e1e1\"><h1 style=\"font-size:20px;margin:0 0 8px\">BJMPC Mail</h1><p style=\"margin:0\">{msg}</p></div></body></html>"
        );
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).as_bytes());
        if let Some(e) = err {
            bail!("connexion refusée : {e}");
        }
        if !ok {
            bail!("réponse OAuth invalide (state)");
        }
        break code.unwrap();
    };

    let r = token_request(
        p,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ],
    )?;
    Ok(Tokens {
        access_token: r.access_token,
        refresh_token: r.refresh_token,
        expires_at: chrono::Utc::now().timestamp() + r.expires_in.unwrap_or(3600),
        id_token: r.id_token,
    })
}

pub fn refresh(p: &Provider, old: &Tokens) -> Result<Tokens> {
    let rt = old.refresh_token.clone().ok_or_else(|| anyhow!("session expirée : reconnectez le compte"))?;
    let scope = p.scopes.join(" ");
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", rt.as_str())];
    if p.client_secret.is_none() {
        form.push(("scope", &scope));
    }
    let r = token_request(p, &form).map_err(|e| anyhow!("session expirée, reconnectez le compte ({e})"))?;
    Ok(Tokens {
        access_token: r.access_token,
        refresh_token: r.refresh_token.or(Some(rt)),
        expires_at: chrono::Utc::now().timestamp() + r.expires_in.unwrap_or(3600),
        id_token: r.id_token.or_else(|| old.id_token.clone()),
    })
}

/// Lit l'adresse e-mail dans le jeton d'identité OpenID (Google), sans vérifier
/// la signature : le jeton vient directement du fournisseur en HTTPS.
pub fn email_from_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let data = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&data).ok()?;
    v.get("email")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// Fournisseur simulé : vérifie le retour navigateur local, le state et l'échange PKCE.
    #[test]
    fn loopback_pkce_flow() {
        let token_srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let token_url: &'static str = Box::leak(format!("http://127.0.0.1:{}/token", token_srv.local_addr().unwrap().port()).into_boxed_str());
        let srv = std::thread::spawn(move || {
            let (mut s, _) = token_srv.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"access_token":"AT","refresh_token":"RT","expires_in":3600}"#;
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
            req
        });
        let p = Provider {
            auth_url: "https://login.exemple/authorize",
            token_url,
            scopes: vec!["mail"],
            client_id: "client-123".into(),
            client_secret: None,
            extra: vec![],
            redirect_host: "127.0.0.1",
        };
        let browser = |url: &str| -> Result<()> {
            let u = url::Url::parse(url).unwrap();
            let get = |k: &str| u.query_pairs().find(|(n, _)| n == k).unwrap().1.to_string();
            assert_eq!(get("code_challenge_method"), "S256");
            let target = format!("{}/?code=CODE42&state={}", get("redirect_uri"), get("state"));
            std::thread::spawn(move || {
                // un premier appel parasite (favicon) doit être ignoré
                let _ = reqwest::blocking::get(target.replace("/?code", "/favicon.ico?x"));
                let r = reqwest::blocking::get(&target).unwrap();
                assert!(r.text().unwrap().contains("Connexion réussie"));
            });
            Ok(())
        };
        let t = authorize(&p, "ben@exemple.fr", &browser).unwrap();
        assert_eq!(t.access_token, "AT");
        assert_eq!(t.refresh_token.as_deref(), Some("RT"));
        let req = srv.join().unwrap();
        assert!(req.contains("code=CODE42"));
        assert!(req.contains("code_verifier="));
        assert!(req.contains("client_id=client-123"));
    }

    #[test]
    fn id_token_email() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"email":"ben@gmail.com"}"#);
        assert_eq!(email_from_id_token(&format!("h.{payload}.s")).as_deref(), Some("ben@gmail.com"));
    }
}
