//! Envoi SMTP (mot de passe ou XOAUTH2).

use std::time::Duration;

use anyhow::{anyhow, Result};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};

use crate::account::{Security, ServerConf};

pub enum Auth {
    Password { user: String, pass: String },
    XOAuth2 { user: String, token: String },
}

fn transport(conf: &ServerConf, auth: &Auth) -> Result<SmtpTransport> {
    let params = TlsParameters::builder(conf.host.clone())
        .dangerous_accept_invalid_certs(conf.allow_invalid_certs)
        .build()?;
    let tls = match conf.security {
        Security::Tls => Tls::Wrapper(params),
        Security::Starttls => Tls::Required(params),
    };
    let (creds, mechs) = match auth {
        Auth::Password { user, pass } => (Credentials::new(user.clone(), pass.clone()), vec![Mechanism::Plain, Mechanism::Login]),
        Auth::XOAuth2 { user, token } => (Credentials::new(user.clone(), token.clone()), vec![Mechanism::Xoauth2]),
    };
    Ok(SmtpTransport::builder_dangerous(conf.host.clone())
        .port(conf.port)
        .tls(tls)
        .credentials(creds)
        .authentication(mechs)
        .timeout(Some(Duration::from_secs(60)))
        .build())
}

pub fn send(conf: &ServerConf, auth: &Auth, msg: &Message) -> Result<()> {
    transport(conf, auth)?
        .send(msg)
        .map_err(|e| anyhow!("envoi SMTP refusé par {} : {e}", conf.host))?;
    Ok(())
}

/// Vérifie que le serveur SMTP répond et accepte la connexion chiffrée.
pub fn test(conf: &ServerConf, auth: &Auth) -> Result<()> {
    match transport(conf, auth)?.test_connection() {
        Ok(true) => Ok(()),
        Ok(false) => Err(anyhow!("le serveur SMTP {} ne répond pas", conf.host)),
        Err(e) => Err(anyhow!("SMTP {} : {e}", conf.host)),
    }
}
