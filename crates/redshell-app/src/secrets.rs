//! SSH passwords, key passphrases and RedShell servers' device tokens kept
//! in the OS keychain: Windows Credential Manager, the macOS login
//! keychain, or the Secret Service on Linux and the BSDs.
//!
//! Each secret is an item of service [`SERVICE`] whose account is
//! [`password_account`], [`passphrase_account`] or
//! [`server_token_account`]. Without a reachable
//! keychain (no Secret Service running) nothing is remembered and
//! everything else keeps working.
//!
//! Keychain calls can block (a D-Bus round trip, an unlock prompt): use
//! [`Secrets`] off the UI thread, e.g. in `cx.background_spawn`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use anyhow::Context as _;
use keyring_core::{CredentialStore, Entry, Error};
use parking_lot::Mutex;
use zeroize::Zeroizing;

/// The keychain service every RedShell item is stored under.
pub const SERVICE: &str = "RedShell";

/// The account of a host's SSH password (`host` is the RedShell host name).
pub fn password_account(host: &str) -> String {
    format!("ssh-password:{host}")
}

/// The account of a key's passphrase (`key` is its absolute path).
pub fn passphrase_account(key: &str) -> String {
    format!("ssh-passphrase:{}", normalize_key_path(key))
}

/// The account of the device token a RedShell server gave this computer
/// (`url` is the server's address).
pub fn server_token_account(url: &str) -> String {
    format!("server-token:{url}")
}

/// `key` with the platform's separators: Windows accepts and prints both
/// `/` and `\\`, and one key must have one account.
pub fn normalize_key_path(key: &str) -> String {
    if cfg!(windows) { key.replace('/', "\\") } else { key.to_owned() }
}

/// Somewhere secrets are kept, by account.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> anyhow::Result<Option<Zeroizing<String>>>;
    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()>;
    /// Removes `account`; nothing stored is not an error.
    fn delete(&self, account: &str) -> anyhow::Result<()>;

    /// Whether anything set is kept (a keychain could be opened).
    fn persistent(&self) -> bool {
        true
    }

    /// Moves the secret of `from` to `to`; nothing stored is not an error.
    fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        if let Some(secret) = self.get(from)? {
            self.set(to, &secret)?;
            self.delete(from)?;
        }
        Ok(())
    }
}

/// The OS keychain, opened on first use.
#[derive(Default)]
pub struct Keychain {
    store: OnceLock<Option<Arc<CredentialStore>>>,
}

impl Keychain {
    fn store(&self) -> anyhow::Result<&Arc<CredentialStore>> {
        let store = self.store.get_or_init(|| match open_native_store() {
            Ok(store) => Some(store),
            Err(err) => {
                log::warn!("no keychain, SSH passwords won't be remembered: {err}");
                None
            }
        });
        store.as_ref().context("no keychain is available")
    }

    fn entry(&self, account: &str) -> anyhow::Result<Entry> {
        Ok(self.store()?.build(SERVICE, account, None)?)
    }
}

impl SecretStore for Keychain {
    fn get(&self, account: &str) -> anyhow::Result<Option<Zeroizing<String>>> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()> {
        Ok(self.entry(account)?.set_password(secret)?)
    }

    fn delete(&self, account: &str) -> anyhow::Result<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn persistent(&self) -> bool {
        self.store().is_ok()
    }
}

#[cfg(windows)]
fn open_native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn open_native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn open_native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(not(any(windows, unix)))]
fn open_native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Err(Error::NoDefaultStore)
}

/// Secrets in memory only: for tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, Zeroizing<String>>>,
}

impl MemoryStore {
    pub fn with(self, account: &str, secret: &str) -> Self {
        self.items.lock().insert(account.to_owned(), Zeroizing::new(secret.to_owned()));
        self
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> anyhow::Result<Option<Zeroizing<String>>> {
        Ok(self.items.lock().get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> anyhow::Result<()> {
        self.items.lock().insert(account.to_owned(), Zeroizing::new(secret.to_owned()));
        Ok(())
    }

    fn delete(&self, account: &str) -> anyhow::Result<()> {
        self.items.lock().remove(account);
        Ok(())
    }
}

/// RedShell's SSH secrets: a [`SecretStore`] read through a cache (so
/// background polling doesn't hit the keychain each time), and the stored
/// passwords a host has refused ("stale"), which are not used again until
/// the user enters a new one.
pub struct Secrets {
    store: Box<dyn SecretStore>,
    cache: Mutex<HashMap<String, Option<Zeroizing<String>>>>,
    stale: Mutex<HashSet<String>>,
}

impl Secrets {
    pub fn new(store: impl SecretStore + 'static) -> Self {
        Self { store: Box::new(store), cache: Mutex::default(), stale: Mutex::default() }
    }

    /// The OS keychain, opened on first use.
    pub fn keychain() -> Self {
        Self::new(Keychain::default())
    }

    /// Whether a remembered secret is kept beyond this run.
    pub fn persistent(&self) -> bool {
        self.store.persistent()
    }

    /// The stored secret of `account`, unless the host refused it. The
    /// keychain is read without holding a lock, so a slow read (an unlock
    /// prompt) holds up only its caller.
    pub fn usable(&self, account: &str) -> Option<Zeroizing<String>> {
        if self.stale.lock().contains(account) {
            return None;
        }
        self.stored(account)
    }

    /// The stored secret of `account`, refused or not.
    fn stored(&self, account: &str) -> Option<Zeroizing<String>> {
        if let Some(cached) = self.cache.lock().get(account) {
            return cached.clone();
        }
        let read = self.store.get(account).unwrap_or_else(|err| {
            log::warn!("couldn't read {account} from the keychain: {err:#}");
            None
        });
        self.cache.lock().insert(account.to_owned(), read.clone());
        read
    }

    /// Stores `secret` for `account` (the user chose to remember it).
    pub fn remember(&self, account: &str, secret: &str) {
        if let Err(err) = self.store_secret(account, secret) {
            log::warn!("couldn't store {account} in the keychain: {err:#}");
        }
    }

    fn store_secret(&self, account: &str, secret: &str) -> anyhow::Result<()> {
        self.stale.lock().remove(account);
        self.store.set(account, secret)?;
        self.cache.lock().insert(account.to_owned(), Some(Zeroizing::new(secret.to_owned())));
        Ok(())
    }

    /// Whether host `name` has a password saved (even one it refused).
    pub fn has_password(&self, name: &str) -> bool {
        self.stored(&password_account(name)).is_some()
    }

    /// Saves `password` as host `name`'s (the host editor).
    pub fn set_password(&self, name: &str, password: &str) -> anyhow::Result<()> {
        self.store_secret(&password_account(name), password)
    }

    /// The host refused the stored secret of `account`.
    pub fn mark_stale(&self, account: &str) {
        self.stale.lock().insert(account.to_owned());
    }

    /// Moves a host's stored password when the host is renamed.
    pub fn rename_host(&self, old: &str, new: &str) {
        let (from, to) = (password_account(old), password_account(new));
        if let Err(err) = self.store.rename(&from, &to) {
            log::warn!("couldn't move {from} to {to} in the keychain: {err:#}");
        }
        let mut cache = self.cache.lock();
        cache.remove(&to);
        if let Some(secret) = cache.remove(&from) {
            cache.insert(to.clone(), secret);
        }
        let mut stale = self.stale.lock();
        if stale.remove(&from) {
            stale.insert(to);
        }
    }

    /// Deletes a host's stored password: the host is deleted, or the user
    /// removed it in the host editor.
    pub fn forget_host(&self, name: &str) {
        self.forget(&password_account(name));
    }

    /// The device token stored for the server at `url`.
    pub fn server_token(&self, url: &str) -> Option<Zeroizing<String>> {
        self.stored(&server_token_account(url))
    }

    /// Keeps the device token of the server at `url`; an error when the
    /// keychain can't, and the token lasts only as long as RedShell runs.
    pub fn set_server_token(&self, url: &str, token: &str) -> anyhow::Result<()> {
        self.store_secret(&server_token_account(url), token)
    }

    /// Deletes what is stored for `account`.
    pub fn forget(&self, account: &str) {
        if let Err(err) = self.store.delete(account) {
            log::warn!("couldn't delete {account} from the keychain: {err:#}");
        }
        self.cache.lock().remove(account);
        self.stale.lock().remove(account);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_passwords_stay_unused_until_a_new_one_is_remembered() {
        let secrets = Secrets::new(MemoryStore::default().with("ssh-password:box", "old"));
        assert_eq!(secrets.usable("ssh-password:box").as_deref().map(String::as_str), Some("old"));
        secrets.mark_stale("ssh-password:box");
        assert!(secrets.usable("ssh-password:box").is_none());
        secrets.remember("ssh-password:box", "new");
        assert_eq!(secrets.usable("ssh-password:box").as_deref().map(String::as_str), Some("new"));
    }

    #[test]
    fn a_refused_password_is_still_saved_until_replaced() {
        let secrets = Secrets::new(MemoryStore::default().with(&password_account("box"), "old"));
        secrets.mark_stale(&password_account("box"));
        assert!(secrets.has_password("box"), "the editor shows it, to change or remove");
        secrets.set_password("box", "new").unwrap();
        assert_eq!(secrets.usable(&password_account("box")).as_deref().map(String::as_str), Some("new"));
        assert!(!secrets.has_password("other"));
    }

    #[test]
    fn server_tokens_are_kept_by_address() {
        let secrets = Secrets::new(MemoryStore::default());
        let url = "https://box.example.ts.net";
        assert!(secrets.server_token(url).is_none());
        secrets.set_server_token(url, "tok").unwrap();
        assert_eq!(secrets.server_token(url).as_deref().map(String::as_str), Some("tok"));
        assert!(secrets.store.get("server-token:https://box.example.ts.net").unwrap().is_some());
        secrets.forget(&server_token_account(url));
        assert!(secrets.server_token(url).is_none());
    }

    #[test]
    fn renaming_and_deleting_a_host_moves_its_password() {
        let secrets = Secrets::new(MemoryStore::default().with(&password_account("old"), "pw"));
        assert!(secrets.usable(&password_account("old")).is_some(), "cached under the old name");
        secrets.rename_host("old", "new");
        assert!(secrets.usable(&password_account("old")).is_none());
        assert_eq!(secrets.usable(&password_account("new")).as_deref().map(String::as_str), Some("pw"));
        secrets.forget_host("new");
        assert!(secrets.usable(&password_account("new")).is_none());
        assert!(secrets.store.get(&password_account("new")).unwrap().is_none());
    }
}
