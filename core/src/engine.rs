//! Point d'entrée unique du moteur, utilisé par l'interface.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;

use crate::account::{secret_key, Account, AccountKind, PALETTE};
use crate::compose::{self, Outgoing};
use crate::config::{default_config_path, Config, Settings};
use crate::imap_sync::{self, Auth as ImapAuth};
use crate::oauth::{self, Provider, Tokens};
use crate::secrets::{KeyringStore, SecretStore};
use crate::smtp::{self, Auth as SmtpAuth};
use crate::store::{self, Archive, ListQuery};
use crate::{google, graph, mime, pop3};

#[derive(Serialize, Clone, Debug)]
pub struct SyncProgress {
    pub account_id: String,
    pub account: String,
    pub folder: String,
    pub done: usize,
    pub total: usize,
    /// "running", "done" ou "error".
    pub status: String,
    pub message: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct AccountView {
    #[serde(flatten)]
    pub account: Account,
    pub protocol: String,
}

pub struct Engine {
    config_path: PathBuf,
    config: RwLock<Config>,
    archive: RwLock<Arc<Archive>>,
    secrets: Box<dyn SecretStore>,
    syncing: Mutex<HashSet<String>>,
}

impl Engine {
    /// Configuration par défaut, ou celle désignée par la variable BJMPC_MAIL_CONFIG
    /// (utile pour une installation portable sur clé USB ou pour les tests).
    pub fn open_default() -> Result<Engine> {
        let path = std::env::var_os("BJMPC_MAIL_CONFIG").map(PathBuf::from).unwrap_or_else(default_config_path);
        Engine::open(&path, Box::new(KeyringStore::new("bjmpc-mail")))
    }

    pub fn open(config_path: &Path, secrets: Box<dyn SecretStore>) -> Result<Engine> {
        let config = Config::load(config_path)?;
        let archive = Archive::open(&config.settings.archive_dir)?;
        if !config_path.exists() {
            config.save(config_path)?;
        }
        Ok(Engine {
            config_path: config_path.to_path_buf(),
            config: RwLock::new(config),
            archive: RwLock::new(Arc::new(archive)),
            secrets,
            syncing: Mutex::new(HashSet::new()),
        })
    }

    pub fn archive(&self) -> Arc<Archive> {
        self.archive.read().unwrap().clone()
    }

    fn save_config(&self) -> Result<()> {
        self.config.read().unwrap().save(&self.config_path)
    }

    // ---------- paramètres ----------

    pub fn settings(&self) -> Settings {
        self.config.read().unwrap().settings.clone()
    }

    /// Changer de dossier d'archive ouvre (ou crée) l'archive à ce nouvel endroit.
    /// Les fichiers existants ne sont pas déplacés : copiez l'ancien dossier avant.
    pub fn update_settings(&self, s: Settings) -> Result<()> {
        let dir_changed = self.config.read().unwrap().settings.archive_dir != s.archive_dir;
        if dir_changed {
            let a = Archive::open(&s.archive_dir)?;
            *self.archive.write().unwrap() = Arc::new(a);
        }
        self.config.write().unwrap().settings = s;
        self.save_config()
    }

    // ---------- comptes ----------

    pub fn accounts(&self) -> Vec<AccountView> {
        self.config
            .read()
            .unwrap()
            .accounts
            .iter()
            .map(|a| AccountView { protocol: a.protocol_label().into(), account: a.clone() })
            .collect()
    }

    pub fn account(&self, id: &str) -> Result<Account> {
        self.config
            .read()
            .unwrap()
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("compte introuvable"))
    }

    fn next_color(&self) -> String {
        let n = self.config.read().unwrap().accounts.len();
        PALETTE[n % PALETTE.len()].to_string()
    }

    /// Vérifie réception et envoi avant d'enregistrer le compte.
    pub fn test_password_account(&self, acc: &Account, password: &str) -> Result<()> {
        match &acc.kind {
            AccountKind::Imap { imap, smtp, username } => {
                let mut s = imap_sync::connect(imap, &ImapAuth::Password { user: username.clone(), pass: password.into() })
                    .context("réception (IMAP)")?;
                let _ = s.logout();
                smtp::test(smtp, &SmtpAuth::Password { user: username.clone(), pass: password.into() }).context("envoi (SMTP)")?;
            }
            AccountKind::Pop3 { pop, smtp, username, .. } => {
                let mut p = pop3::Pop3::connect(pop).context("réception (POP3)")?;
                p.login(username, password).context("réception (POP3)")?;
                let _ = p.quit();
                smtp::test(smtp, &SmtpAuth::Password { user: username.clone(), pass: password.into() }).context("envoi (SMTP)")?;
            }
            _ => bail!("ce type de compte se connecte par OAuth2"),
        }
        Ok(())
    }

    pub fn add_password_account(&self, mut acc: Account, password: &str, test: bool) -> Result<Account> {
        if test {
            self.test_password_account(&acc, password)?;
        }
        acc.id = uuid::Uuid::new_v4().to_string();
        if acc.color.is_empty() {
            acc.color = self.next_color();
        }
        self.secrets.set(&acc.secret_key(), password)?;
        self.config.write().unwrap().accounts.push(acc.clone());
        self.save_config()?;
        Ok(acc)
    }

    fn provider(&self, kind: &AccountKind) -> Result<Provider> {
        let o = self.settings().oauth;
        match kind {
            AccountKind::Microsoft => Ok(Provider::microsoft(&o.microsoft_client_id)),
            AccountKind::Google => Ok(Provider::google(&o.google_client_id, &o.google_client_secret)),
            _ => bail!("compte sans OAuth2"),
        }
    }

    /// Ouvre le navigateur pour la connexion Microsoft ou Google, puis crée le compte.
    pub fn add_oauth_account(
        &self,
        provider: &str,
        login_hint: &str,
        display_name: &str,
        open_url: &dyn Fn(&str) -> Result<()>,
    ) -> Result<Account> {
        let kind = match provider {
            "microsoft" => AccountKind::Microsoft,
            "google" => AccountKind::Google,
            other => bail!("fournisseur inconnu : {other}"),
        };
        let mut tokens = oauth::authorize(&self.provider(&kind)?, login_hint, open_url)?;
        let (name, email) = match kind {
            AccountKind::Microsoft => graph::me(&tokens.access_token)?,
            _ => {
                let email = tokens
                    .id_token
                    .as_deref()
                    .and_then(oauth::email_from_id_token)
                    .unwrap_or_else(|| login_hint.to_string());
                (String::new(), email)
            }
        };
        if email.is_empty() {
            bail!("adresse e-mail du compte introuvable");
        }
        tokens.id_token = None; // inutile ensuite : on ne garde que le nécessaire dans le coffre
        if let Some(existing) = self.config.read().unwrap().accounts.iter().find(|a| a.email.eq_ignore_ascii_case(&email) && a.is_oauth()) {
            // reconnexion d'un compte existant : on remplace simplement les jetons
            self.secrets.set(&existing.secret_key(), &serde_json::to_string(&tokens)?)?;
            return Ok(existing.clone());
        }
        let acc = Account {
            id: uuid::Uuid::new_v4().to_string(),
            display_name: if !display_name.is_empty() { display_name.to_string() } else if !name.is_empty() { name } else { email.clone() },
            email,
            color: self.next_color(),
            signature: String::new(),
            kind,
        };
        self.secrets.set(&acc.secret_key(), &serde_json::to_string(&tokens)?)?;
        self.config.write().unwrap().accounts.push(acc.clone());
        self.save_config()?;
        Ok(acc)
    }

    /// Modifie un compte (nom affiché, signature, couleur, serveurs). Mot de passe facultatif.
    pub fn update_account(&self, acc: Account, password: Option<&str>) -> Result<()> {
        {
            let mut cfg = self.config.write().unwrap();
            let slot = cfg.accounts.iter_mut().find(|a| a.id == acc.id).ok_or_else(|| anyhow!("compte introuvable"))?;
            *slot = acc.clone();
        }
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            self.secrets.set(&acc.secret_key(), p)?;
        }
        self.save_config()
    }

    pub fn remove_account(&self, id: &str, delete_local: bool) -> Result<()> {
        let acc = self.account(id)?;
        if delete_local {
            self.archive().forget_account(&acc.id, &acc.email)?;
        }
        let _ = self.secrets.delete(&acc.secret_key());
        self.config.write().unwrap().accounts.retain(|a| a.id != id);
        self.save_config()
    }

    fn password(&self, acc: &Account) -> Result<String> {
        self.secrets
            .get(&secret_key(&acc.id, false))?
            .ok_or_else(|| anyhow!("mot de passe absent pour {} : modifiez le compte pour le saisir", acc.email))
    }

    fn access_token(&self, acc: &Account) -> Result<String> {
        let key = secret_key(&acc.id, true);
        let raw = self.secrets.get(&key)?.ok_or_else(|| anyhow!("{} n'est plus connecté : reconnectez le compte", acc.email))?;
        let tokens: Tokens = serde_json::from_str(&raw)?;
        if !tokens.expired() {
            return Ok(tokens.access_token);
        }
        let fresh = oauth::refresh(&self.provider(&acc.kind)?, &tokens)?;
        self.secrets.set(&key, &serde_json::to_string(&fresh)?)?;
        Ok(fresh.access_token)
    }

    fn imap_session(&self, acc: &Account) -> Result<imap_sync::Session> {
        match &acc.kind {
            AccountKind::Imap { imap, username, .. } => {
                imap_sync::connect(imap, &ImapAuth::Password { user: username.clone(), pass: self.password(acc)? })
            }
            AccountKind::Google => {
                imap_sync::connect(&google::imap_conf(), &ImapAuth::XOAuth2 { user: acc.email.clone(), token: self.access_token(acc)? })
            }
            _ => bail!("pas d'IMAP pour ce compte"),
        }
    }

    // ---------- synchronisation ----------

    pub fn is_syncing(&self) -> bool {
        !self.syncing.lock().unwrap().is_empty()
    }

    pub fn sync_account(&self, id: &str, progress: &dyn Fn(SyncProgress)) -> Result<()> {
        if !self.syncing.lock().unwrap().insert(id.to_string()) {
            return Ok(()); // déjà en cours
        }
        let r = self.sync_account_inner(id, progress);
        self.syncing.lock().unwrap().remove(id);
        let acc_name = self.account(id).map(|a| a.email).unwrap_or_default();
        progress(SyncProgress {
            account_id: id.into(),
            account: acc_name,
            folder: String::new(),
            done: 0,
            total: 0,
            status: if r.is_ok() { "done".into() } else { "error".into() },
            message: r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default(),
        });
        r
    }

    fn sync_account_inner(&self, id: &str, progress: &dyn Fn(SyncProgress)) -> Result<()> {
        let acc = self.account(id)?;
        let archive = self.archive();
        let p = |folder: &str, done: usize, total: usize| {
            progress(SyncProgress {
                account_id: acc.id.clone(),
                account: acc.email.clone(),
                folder: folder.to_string(),
                done,
                total,
                status: "running".into(),
                message: String::new(),
            })
        };
        p("", 0, 0);
        match &acc.kind {
            AccountKind::Imap { .. } => {
                let mut s = self.imap_session(&acc)?;
                imap_sync::sync(&archive, &acc.id, &acc.email, &mut s, false, &|x| p(x.folder, x.done, x.total))?;
            }
            AccountKind::Google => {
                let mut s = self.imap_session(&acc)?;
                imap_sync::sync(&archive, &acc.id, &acc.email, &mut s, true, &|x| p(x.folder, x.done, x.total))?;
                let token = self.access_token(&acc)?;
                p("Agenda", 0, 0);
                if let Err(e) = google::sync_calendar(&archive, &acc.id, &token) {
                    log::warn!("agenda Google : {e}");
                }
                p("Contacts", 0, 0);
                if let Err(e) = google::sync_contacts(&archive, &acc.id, &token) {
                    log::warn!("contacts Google : {e}");
                }
            }
            AccountKind::Pop3 { pop, username, leave_on_server_days, .. } => {
                let pass = self.password(&acc)?;
                pop3::sync(&archive, &acc.id, &acc.email, pop, username, &pass, *leave_on_server_days, &|d, t| p("Boîte de réception", d, t))?;
            }
            AccountKind::Microsoft => {
                let token = self.access_token(&acc)?;
                graph::sync(&archive, &acc.id, &acc.email, &token, &|f, d, t| p(f, d, t))?;
            }
        }
        Ok(())
    }

    /// Synchronise tous les comptes l'un après l'autre ; une erreur n'arrête pas les autres.
    pub fn sync_all(&self, progress: &dyn Fn(SyncProgress)) -> Vec<(String, Result<()>)> {
        let ids: Vec<String> = self.config.read().unwrap().accounts.iter().map(|a| a.id.clone()).collect();
        ids.into_iter().map(|id| { let r = self.sync_account(&id, progress); (id, r) }).collect()
    }

    // ---------- messages ----------

    pub fn list_messages(&self, q: &ListQuery) -> Result<Vec<store::MessageSummary>> {
        self.archive().list_messages(q)
    }

    pub fn message(&self, id: i64) -> Result<store::MessageDetail> {
        self.archive().message(id)
    }

    /// Lu / non lu : appliqué tout de suite en local, puis sur le serveur.
    /// Une erreur côté serveur est renvoyée mais l'état local reste modifié.
    pub fn set_seen(&self, id: i64, seen: bool) -> Result<()> {
        let archive = self.archive();
        archive.set_seen_local(id, seen)?;
        let (acc_id, folder_id, remote_id, _) = archive.locate(id)?;
        if remote_id.starts_with("local:") {
            return Ok(());
        }
        let acc = self.account(&acc_id)?;
        match acc.kind {
            AccountKind::Imap { .. } | AccountKind::Google => {
                let folder = archive.folder(folder_id)?;
                let mut s = self.imap_session(&acc)?;
                imap_sync::set_seen(&mut s, &folder.remote_name, &remote_id, seen)?;
                let _ = s.logout();
            }
            AccountKind::Microsoft => graph::set_read(&self.access_token(&acc)?, &remote_id, seen)?,
            AccountKind::Pop3 { .. } => {}
        }
        Ok(())
    }

    /// « Supprimer » : le message passe dans la corbeille du serveur et dans la corbeille
    /// locale. Le fichier .eml n'est jamais effacé.
    pub fn delete_message(&self, id: i64) -> Result<()> {
        let archive = self.archive();
        archive.set_local_trash(id, true)?;
        let (acc_id, folder_id, remote_id, _) = archive.locate(id)?;
        if remote_id.starts_with("local:") {
            return Ok(());
        }
        let acc = self.account(&acc_id)?;
        match acc.kind {
            AccountKind::Imap { .. } | AccountKind::Google => {
                let folder = archive.folder(folder_id)?;
                let trash = archive.folder_by_role(&acc.id, "trash")?.map(|f| f.remote_name);
                let mut s = self.imap_session(&acc)?;
                imap_sync::delete(&mut s, &folder.remote_name, &remote_id, trash.as_deref())?;
                let _ = s.logout();
            }
            AccountKind::Microsoft => graph::move_to_trash(&self.access_token(&acc)?, &remote_id)?,
            AccountKind::Pop3 { .. } => {}
        }
        Ok(())
    }

    pub fn restore_message(&self, id: i64) -> Result<()> {
        self.archive().set_local_trash(id, false)
    }

    pub fn save_attachment(&self, id: i64, index: usize, dest: &Path) -> Result<()> {
        let raw = self.archive().raw(id)?;
        let (_, data) = mime::attachment(&raw, index).ok_or_else(|| anyhow!("pièce jointe introuvable"))?;
        std::fs::write(dest, data)?;
        Ok(())
    }

    /// Écrit la pièce jointe dans un dossier temporaire et renvoie son chemin (pour l'ouvrir).
    pub fn attachment_to_temp(&self, id: i64, index: usize) -> Result<PathBuf> {
        let raw = self.archive().raw(id)?;
        let (name, data) = mime::attachment(&raw, index).ok_or_else(|| anyhow!("pièce jointe introuvable"))?;
        let dir = std::env::temp_dir().join("bjmpc-mail").join(id.to_string());
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(store::safe_name(&name));
        std::fs::write(&path, data)?;
        Ok(path)
    }

    // ---------- envoi ----------

    pub fn send(&self, out: &Outgoing) -> Result<()> {
        let acc = self.account(&out.account_id)?;
        let archive = self.archive();
        let mut extra = vec![];
        if let Some(fid) = out.forward_of {
            let raw = archive.raw(fid)?;
            let b = mime::body(&raw);
            for a in b.attachments {
                if let Some(x) = mime::attachment(&raw, a.index) {
                    extra.push(x);
                }
            }
        }
        let graph_mode = matches!(acc.kind, AccountKind::Microsoft);
        let msg = compose::build(&acc, out, extra, graph_mode)?;
        let raw = msg.formatted();

        let mut server_sent: Option<String> = None;
        match &acc.kind {
            AccountKind::Imap { smtp: conf, username, .. } => {
                smtp::send(conf, &SmtpAuth::Password { user: username.clone(), pass: self.password(&acc)? }, &msg)?;
                server_sent = archive.folder_by_role(&acc.id, "sent")?.map(|f| f.remote_name);
            }
            AccountKind::Pop3 { smtp: conf, username, .. } => {
                smtp::send(conf, &SmtpAuth::Password { user: username.clone(), pass: self.password(&acc)? }, &msg)?;
            }
            AccountKind::Google => {
                smtp::send(&google::smtp_conf(), &SmtpAuth::XOAuth2 { user: acc.email.clone(), token: self.access_token(&acc)? }, &msg)?;
            }
            AccountKind::Microsoft => graph::send_mime(&self.access_token(&acc)?, &raw)?,
        }

        // Copie locale immédiate dans « Envoyés » (remplacée par la copie serveur à la prochaine synchro).
        let folder_id = match archive.folder_by_role(&acc.id, "sent")? {
            Some(f) => f.id,
            None => archive.upsert_folder(&acc.id, "__local_sent", "Envoyés", "sent")?,
        };
        archive.save_message(&acc.email, &acc.id, folder_id, &format!("local:{}", uuid::Uuid::new_v4()), &raw, true, false)?;

        // IMAP classique : le serveur ne range pas lui-même le message envoyé.
        if let Some(sent) = server_sent {
            if let Ok(mut s) = self.imap_session(&acc) {
                if let Err(e) = imap_sync::append_sent(&mut s, &sent, &raw) {
                    log::warn!("copie dans Envoyés sur le serveur impossible : {e}");
                }
                let _ = s.logout();
            }
        }
        Ok(())
    }
}
