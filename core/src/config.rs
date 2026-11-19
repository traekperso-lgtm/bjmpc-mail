use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::account::Account;

/// Identifiants des applications OAuth2 enregistrées par l'utilisateur
/// (portail Azure / Google Cloud). Voir le README.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct OAuthApps {
    #[serde(default)]
    pub microsoft_client_id: String,
    #[serde(default)]
    pub google_client_id: String,
    /// Google exige ce « secret » même pour une appli de bureau (il n'est pas confidentiel).
    #[serde(default)]
    pub google_client_secret: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    /// Dossier racine de l'archive locale (.eml + index).
    pub archive_dir: PathBuf,
    /// Intervalle de synchronisation automatique, en minutes (0 = manuel).
    #[serde(default = "default_interval")]
    pub sync_interval_min: u32,
    /// "light", "dark" ou "system".
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Charger les images distantes des messages HTML (désactivé = vie privée).
    #[serde(default)]
    pub remote_images: bool,
    #[serde(default)]
    pub oauth: OAuthApps,
}

fn default_interval() -> u32 {
    5
}
fn default_theme() -> String {
    "system".into()
}
fn default_accent() -> String {
    "#0F6CBD".into()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            archive_dir: default_archive_dir(),
            sync_interval_min: default_interval(),
            theme: default_theme(),
            accent: default_accent(),
            remote_images: false,
            oauth: OAuthApps::default(),
        }
    }
}

/// Windows : Documents\BJMPC Mail ; Linux : ~/.local/share/bjmpc-mail
pub fn default_archive_dir() -> PathBuf {
    if cfg!(windows) {
        dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("BJMPC Mail")
    } else {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("bjmpc-mail")
    }
}

pub fn default_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bjmpc-mail")
        .join("config.json")
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Config {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub accounts: Vec<Account>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        if !path.exists() {
            return Ok(Config::default());
        }
        let data = std::fs::read_to_string(path)
            .with_context(|| format!("lecture de {}", path.display()))?;
        serde_json::from_str(&data).with_context(|| format!("fichier de configuration invalide : {}", path.display()))
    }

    /// Écriture atomique (fichier temporaire puis renommage).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}
