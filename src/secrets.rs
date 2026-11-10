//! Secret storage and redaction.
//!
//! Decision (quality-security standards, skill `security-and-hardening`):
//! API keys and OAuth tokens MUST NOT live in SQLite in plaintext and MUST NOT
//! appear in logs. They are stored in the **Windows Credential Manager** through
//! the `keyring` crate (safe wrapper, no `unsafe` in this crate) and the DB keeps
//! only non-secret configuration.
//!
//! `MemoryStore` exists so unit tests never touch the real credential store.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::{AppError, Result};

/// Credential Manager service name used for every entry.
pub const SERVICE: &str = "tordownloader-pro";

pub const KEY_TORBOX: &str = "torbox_token";
pub const KEY_REALDEBRID: &str = "realdebrid_token";
pub const KEY_REALDEBRID_REFRESH: &str = "realdebrid_refresh_token";
pub const KEY_REALDEBRID_CLIENT_ID: &str = "realdebrid_client_id";
pub const KEY_REALDEBRID_CLIENT_SECRET: &str = "realdebrid_client_secret";
pub const KEY_TMDB: &str = "tmdb_api_key";
pub const KEY_JACKETT: &str = "jackett_api_key";

/// Every secret the app knows about.
pub const ALL_KEYS: &[&str] = &[
    KEY_TORBOX,
    KEY_REALDEBRID,
    KEY_REALDEBRID_REFRESH,
    KEY_REALDEBRID_CLIENT_ID,
    KEY_REALDEBRID_CLIENT_SECRET,
    KEY_TMDB,
    KEY_JACKETT,
];

/// Storage abstraction so tests never touch the OS credential store.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// Windows Credential Manager implementation.
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    pub fn new() -> Self {
        Self {
            service: SERVICE.to_string(),
        }
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, key).map_err(|e| {
            AppError::Config(format!("no se pudo abrir el almacén de credenciales: {e}"))
        })
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AppError::Config(format!(
                "no se pudo leer la credencial '{key}': {e}"
            ))),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        if value.is_empty() {
            return self.delete(key);
        }
        self.entry(key)?
            .set_password(value)
            .map_err(|e| AppError::Config(format!("no se pudo guardar la credencial '{key}': {e}")))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::Config(format!(
                "no se pudo borrar la credencial '{key}': {e}"
            ))),
        }
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    entries: Mutex<HashMap<String, String>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| AppError::Config("secret store poisoned".into()))?;
        Ok(guard.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| AppError::Config("secret store poisoned".into()))?;
        if value.is_empty() {
            guard.remove(key);
        } else {
            guard.insert(key.to_string(), value.to_string());
        }
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| AppError::Config("secret store poisoned".into()))?;
        guard.remove(key);
        Ok(())
    }
}

/// Redact a secret for logs: keeps nothing but a length hint.
///
/// `redact("abcdef123456")` -> `"*** (12)"`; never returns any character of the
/// input, so a redacted value can be logged safely.
pub fn redact(value: &str) -> String {
    if value.is_empty() {
        "*** (0)".to_string()
    } else {
        format!("*** ({})", value.chars().count())
    }
}

/// Redact credentials that appear inside a URL (debrid CDN links are signed).
///
/// `https://host/file?token=abc&x=1` -> `https://host/file?token=***&x=1`
pub fn redact_url(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(mut u) => {
            if !u.username().is_empty() {
                let _ = u.set_username("***");
            }
            if u.password().is_some() {
                let _ = u.set_password(Some("***"));
            }
            let pairs: Vec<(String, String)> = u
                .query_pairs()
                .map(|(k, v)| {
                    let sensitive = {
                        let k = k.to_ascii_lowercase();
                        k.contains("token")
                            || k.contains("key")
                            || k.contains("sig")
                            || k.contains("auth")
                            || k.contains("password")
                    };
                    if sensitive {
                        (k.into_owned(), "***".to_string())
                    } else {
                        (k.into_owned(), v.into_owned())
                    }
                })
                .collect();
            if !pairs.is_empty() {
                let mut qp = u.query_pairs_mut();
                qp.clear();
                for (k, v) in &pairs {
                    qp.append_pair(k, v);
                }
            }
            u.to_string()
        }
        Err(_) => "***".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_roundtrip() {
        let store = MemoryStore::new();
        assert_eq!(store.get(KEY_TORBOX).unwrap(), None);
        store.set(KEY_TORBOX, "secret-token").unwrap();
        assert_eq!(
            store.get(KEY_TORBOX).unwrap().as_deref(),
            Some("secret-token")
        );
        store.set(KEY_TORBOX, "").unwrap();
        assert_eq!(store.get(KEY_TORBOX).unwrap(), None);
    }

    #[test]
    fn redact_never_leaks_characters() {
        let out = redact("supersecret");
        assert!(!out.contains("supersecret"));
        assert!(!out.contains('s'));
        assert!(out.contains("11"));
    }

    #[test]
    fn redact_url_hides_signed_query_values() {
        let out = redact_url("https://dl.torbox.app/x/file.mkv?token=abc123&user=me");
        assert!(!out.contains("abc123"), "token leaked: {out}");
        assert!(out.contains("user=me"));
    }
}
