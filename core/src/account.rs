use serde::{Deserialize, Serialize};

/// Chiffrement de la connexion à un serveur.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS dès la connexion (IMAP 993, POP3 995, SMTP 465).
    Tls,
    /// Connexion en clair puis STARTTLS obligatoire (IMAP 143, POP3 110, SMTP 587).
    Starttls,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServerConf {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// Accepter un certificat auto-signé (serveur maison, tests). Désactivé par défaut.
    #[serde(default)]
    pub allow_invalid_certs: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AccountKind {
    /// IMAP pour la réception, SMTP pour l'envoi, identifiant + mot de passe.
    Imap {
        imap: ServerConf,
        smtp: ServerConf,
        username: String,
    },
    /// POP3 pour la réception, SMTP pour l'envoi.
    Pop3 {
        pop: ServerConf,
        smtp: ServerConf,
        username: String,
        /// Supprimer du serveur au bout de N jours (None = laisser indéfiniment).
        #[serde(default)]
        leave_on_server_days: Option<u32>,
    },
    /// Outlook.fr / Hotmail / Microsoft 365 via Microsoft Graph (OAuth2).
    Microsoft,
    /// Gmail via IMAP/SMTP XOAUTH2, plus agenda et contacts Google (OAuth2).
    Google,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Account {
    pub id: String,
    /// Adresse e-mail du compte.
    pub email: String,
    /// Nom affiché dans « De : ».
    pub display_name: String,
    /// Couleur de la pastille dans l'interface.
    pub color: String,
    #[serde(default)]
    pub signature: String,
    pub kind: AccountKind,
}

impl Account {
    /// Libellé court du protocole, affiché dans l'interface.
    pub fn protocol_label(&self) -> &'static str {
        match self.kind {
            AccountKind::Imap { .. } => "IMAP",
            AccountKind::Pop3 { .. } => "POP3",
            AccountKind::Microsoft => "GRAPH",
            AccountKind::Google => "OAUTH2",
        }
    }

    pub fn is_oauth(&self) -> bool {
        matches!(self.kind, AccountKind::Microsoft | AccountKind::Google)
    }

    pub fn secret_key(&self) -> String {
        secret_key(&self.id, self.is_oauth())
    }
}

pub fn secret_key(account_id: &str, oauth: bool) -> String {
    if oauth {
        format!("{account_id}:oauth")
    } else {
        format!("{account_id}:password")
    }
}

pub const PALETTE: [&str; 6] = ["#0F6CBD", "#C4314B", "#107C41", "#8A6A00", "#8764B8", "#CA5010"];
