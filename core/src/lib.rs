//! Moteur de BJMPC Mail.
//!
//! Principe : chaque protocole (IMAP, POP3, Microsoft Graph, Gmail) est un
//! « connecteur » qui ramène les messages au format standard RFC 5322 (.eml).
//! L'[`store::Archive`] les écrit sur le disque, un fichier par message, et
//! tient un index SQLite (FTS5) pour la recherche hors ligne. L'archive reste
//! lisible sans l'application (Thunderbird, Outlook, éditeur de texte…).

pub mod account;
pub mod compose;
pub mod config;
pub mod engine;
pub mod google;
pub mod graph;
pub mod imap_sync;
pub mod mime;
pub mod net;
pub mod oauth;
pub mod pop3;
pub mod secrets;
pub mod smtp;
pub mod store;

pub use account::{Account, AccountKind, Security, ServerConf};
pub use compose::{Outgoing, OutgoingAttachment};
pub use config::Settings;
pub use engine::{AccountView, Engine, SyncProgress};
pub use store::{FolderInfo, ListQuery, MessageDetail, MessageSummary};
