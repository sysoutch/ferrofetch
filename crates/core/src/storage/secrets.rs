//! Passwords live in the OS credential store, never in a file we write.
//! The only module that touches the platform credential API.

use std::collections::HashMap;
use std::sync::Mutex;

use ferrofetch_shared::{proxy_address, LoginHost, Settings};

use super::{Result, StorageError};

/// Entries show up under this name in the system's password store (the Credential
/// Manager on Windows, the keychain on macOS, the secret service on Linux).
const SERVICE_NAME: &str = "Ferrofetch";
const LOGIN_KEY_PREFIX: &str = "login:";
const PROXY_KEY_PREFIX: &str = "proxy:";

pub trait SecretStore: Send + Sync {
    /// `Ok(None)` when nothing is stored under `key`; an error when the store itself
    /// cannot be reached (no secret service on a Linux desktop, a locked keychain).
    /// The two are different things: "no password" sends a request without a login,
    /// "cannot be reached" is something the user has to be told.
    fn read(&self, key: &str) -> Result<Option<String>>;
    /// `read` for callers to whom an unreachable store and a missing entry are the
    /// same (tests looking into a store). The engine reads with `read`.
    fn get(&self, key: &str) -> Option<String> {
        self.read(key).ok().flatten()
    }
    fn set(&self, key: &str, password: &str) -> Result<()>;
    /// Deleting an entry that does not exist succeeds.
    fn delete(&self, key: &str) -> Result<()>;
}

/// The real store: whatever the system offers (see `SERVICE_NAME`).
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyringSecrets;

impl KeyringSecrets {
    fn entry(key: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE_NAME, key).map_err(|e| secret_error(key, e))
    }
}

fn secret_error(key: &str, e: keyring::Error) -> StorageError {
    // The key names a host or proxy, never the password.
    StorageError::Secret(format!("entry \"{key}\": {e}"))
}

impl SecretStore for KeyringSecrets {
    fn read(&self, key: &str) -> Result<Option<String>> {
        match Self::entry(key)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // Anything else is the store's own trouble, not a missing entry.
            Err(e) => Err(secret_error(key, e)),
        }
    }

    fn set(&self, key: &str, password: &str) -> Result<()> {
        Self::entry(key)?.set_password(password).map_err(|e| secret_error(key, e))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match Self::entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(secret_error(key, e)),
        }
    }
}

/// In-memory store for tests of this crate and of the engine.
#[derive(Debug, Default)]
pub struct MemorySecrets {
    entries: Mutex<HashMap<String, String>>,
}

impl MemorySecrets {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl SecretStore for MemorySecrets {
    fn read(&self, key: &str) -> Result<Option<String>> {
        Ok(self.map().get(key).cloned())
    }

    fn set(&self, key: &str, password: &str) -> Result<()> {
        self.map().insert(key.to_string(), password.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.map().remove(key);
        Ok(())
    }
}

/// Key for a proxy's password: its address as the settings pages compute it too
/// (`ferrofetch_shared::proxy_address`: trimmed host in lower case, and port), so a
/// password the pages decide to delete is the one the clients read.
pub fn proxy_key(host: &str, port: u16) -> String {
    match proxy_address(host, port) {
        Some(address) => format!("{PROXY_KEY_PREFIX}{address}"),
        // No host, no proxy: never read, but the key stays well-formed.
        None => format!("{PROXY_KEY_PREFIX}:{port}"),
    }
}

fn login_key(host: &str) -> String {
    format!("{LOGIN_KEY_PREFIX}{}", normalize_host(host))
}

/// Host names compare case-insensitively; one spelling keeps one entry per host.
fn normalize_host(host: &str) -> String {
    host.trim().to_lowercase()
}

/// Adds or updates the login for `host`. The password goes to the secret
/// store first, so a failure there leaves `settings` unchanged.
pub fn set_login(
    settings: &mut Settings,
    secrets: &dyn SecretStore,
    host: &str,
    username: &str,
    password: &str,
) -> Result<()> {
    let host = normalize_host(host);
    secrets.set(&login_key(&host), password)?;
    match settings.login_hosts.iter_mut().find(|l| normalize_host(&l.host) == host) {
        Some(existing) => {
            existing.host = host;
            existing.username = username.to_string();
        }
        None => settings.login_hosts.push(LoginHost { host, username: username.to_string() }),
    }
    Ok(())
}

pub fn remove_login(settings: &mut Settings, secrets: &dyn SecretStore, host: &str) -> Result<()> {
    let host = normalize_host(host);
    secrets.delete(&login_key(&host))?;
    settings.login_hosts.retain(|l| normalize_host(&l.host) != host);
    Ok(())
}

/// `(username, password)` for exactly this host (no parent-domain matching).
/// `None` when no login is configured or its password is missing. Also `None` when the
/// store cannot be reached: the request then goes without a login, and the store the
/// engine reads through (`WatchedSecrets`) has told the user why.
pub fn lookup_login(
    settings: &Settings,
    secrets: &dyn SecretStore,
    host: &str,
) -> Option<(String, String)> {
    let host = normalize_host(host);
    let entry = settings.login_hosts.iter().find(|l| normalize_host(&l.host) == host)?;
    let password = secrets.read(&login_key(&host)).ok().flatten()?;
    Some((entry.username.clone(), password))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real Windows Credential Manager, so it only runs on request:
    /// `cargo test -p ferrofetch-core -- --ignored keyring`.
    #[test]
    #[ignore]
    fn keyring_round_trip() {
        let store = KeyringSecrets;
        let key = "test:ferrofetch-keyring-round-trip";
        store.delete(key).unwrap();
        assert_eq!(store.get(key), None);
        store.set(key, "s3cret").unwrap();
        let read = store.get(key);
        store.set(key, "changed").unwrap();
        let changed = store.get(key);
        store.delete(key).unwrap();
        let after = store.get(key);
        store.delete(key).unwrap(); // deleting twice is fine
        assert_eq!(read.as_deref(), Some("s3cret"));
        assert_eq!(changed.as_deref(), Some("changed"));
        assert_eq!(after, None);
    }
}
