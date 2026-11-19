//! Mots de passe et jetons OAuth : jamais dans le fichier de configuration,
//! toujours dans le coffre du système (Gestionnaire d'identification Windows,
//! Secret Service / KWallet sous Linux).

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{anyhow, Result};

const VAULT_HELP: &str = if cfg!(windows) {
    "coffre de mots de passe Windows (Gestionnaire d'identification) inaccessible"
} else {
    "coffre de mots de passe du système inaccessible : activez KWallet (KDE) ou GNOME Keyring avec le service « Secret Service »"
};

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// Coffre du système. Les secrets longs (jetons OAuth Microsoft : plusieurs Ko) sont
/// découpés en plusieurs entrées, car Windows limite chaque entrée à 2 560 octets.
pub struct KeyringStore(Chunked<RawKeyring>);

impl KeyringStore {
    pub fn new(service: &str) -> Self {
        KeyringStore(Chunked { inner: RawKeyring { service: service.to_string() }, max: 1000 })
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.0.delete(key)
    }
}

const CHUNK_MARK: &str = "\u{1}chunks:";

/// Découpe les valeurs plus longues que `max` caractères en entrées `clé#0`, `clé#1`…
pub struct Chunked<S: SecretStore> {
    pub inner: S,
    pub max: usize,
}

impl<S: SecretStore> Chunked<S> {
    fn parts(&self, key: &str) -> Result<usize> {
        Ok(match self.inner.get(key)? {
            Some(v) if v.starts_with(CHUNK_MARK) => v[CHUNK_MARK.len()..].parse().unwrap_or(0),
            _ => 0,
        })
    }
}

impl<S: SecretStore> SecretStore for Chunked<S> {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let Some(v) = self.inner.get(key)? else { return Ok(None) };
        if !v.starts_with(CHUNK_MARK) {
            return Ok(Some(v));
        }
        let n: usize = v[CHUNK_MARK.len()..].parse().map_err(|_| anyhow!("secret corrompu dans le coffre"))?;
        let mut out = String::new();
        for i in 0..n {
            out.push_str(&self.inner.get(&format!("{key}#{i}"))?.ok_or_else(|| anyhow!("secret incomplet dans le coffre : reconnectez le compte"))?);
        }
        Ok(Some(out))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let old = self.parts(key)?;
        let chars: Vec<char> = value.chars().collect();
        let n = if chars.len() <= self.max { 0 } else { chars.len().div_ceil(self.max) };
        for (i, c) in chars.chunks(self.max).enumerate().take(n) {
            self.inner.set(&format!("{key}#{i}"), &c.iter().collect::<String>())?;
        }
        if n == 0 {
            self.inner.set(key, value)?;
        } else {
            self.inner.set(key, &format!("{CHUNK_MARK}{n}"))?;
        }
        for i in n..old {
            self.inner.delete(&format!("{key}#{i}"))?;
        }
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        for i in 0..self.parts(key)? {
            self.inner.delete(&format!("{key}#{i}"))?;
        }
        self.inner.delete(key)
    }
}

pub struct RawKeyring {
    service: String,
}

impl SecretStore for RawKeyring {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let entry = keyring::Entry::new(&self.service, key)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(anyhow!("{} ({e})", VAULT_HELP)),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        keyring::Entry::new(&self.service, key)?
            .set_password(value)
            .map_err(|e| anyhow!("{} ({e})", VAULT_HELP))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match keyring::Entry::new(&self.service, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// Coffre en mémoire, pour les tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Coffre qui refuse, comme Windows, les valeurs trop longues.
    struct Limited(MemoryStore);
    impl SecretStore for Limited {
        fn get(&self, k: &str) -> Result<Option<String>> { self.0.get(k) }
        fn set(&self, k: &str, v: &str) -> Result<()> {
            if v.encode_utf16().count() * 2 > 2560 { anyhow::bail!("TooLong") }
            self.0.set(k, v)
        }
        fn delete(&self, k: &str) -> Result<()> { self.0.delete(k) }
    }

    #[test]
    fn long_tokens_are_chunked() {
        let store = Chunked { inner: Limited(MemoryStore::default()), max: 1000 };
        let long: String = "jéton".repeat(1500); // 7 500 caractères
        store.set("acc:oauth", &long).unwrap();
        assert_eq!(store.get("acc:oauth").unwrap().as_deref(), Some(long.as_str()));
        store.set("acc:oauth", "court").unwrap();
        assert_eq!(store.get("acc:oauth").unwrap().as_deref(), Some("court"));
        assert!(store.inner.get("acc:oauth#0").unwrap().is_none(), "anciens morceaux effacés");
        store.set("acc:oauth", &long).unwrap();
        store.delete("acc:oauth").unwrap();
        assert!(store.get("acc:oauth").unwrap().is_none());
        assert!(store.inner.get("acc:oauth#3").unwrap().is_none());
    }
}
