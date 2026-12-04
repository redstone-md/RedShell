//! Passkeys and passkey-only sign-in.
//!
//! A passkey row keeps the credential as `webauthn-rs` serialises it (its
//! public key and counters; nothing secret), its credential id for lookup,
//! the user's name for it and when it was last used. Passkey-only mode can
//! only be on while the user has a passkey: the checks are part of the
//! statements that change either, so the `user` CLI running beside the
//! server cannot slip between them.

use redshell_protocol::Passkey;
use rusqlite::{OptionalExtension as _, params};

use super::Store;
use crate::now_ms;

/// A stored passkey found by its credential id, for signing in.
#[derive(Debug, Clone)]
pub struct StoredPasskey {
    pub id: i64,
    pub user: redshell_protocol::User,
    /// The user's WebAuthn id, which the authenticator must report too.
    pub webauthn_id: Vec<u8>,
    /// The `webauthn_rs` passkey as JSON.
    pub credential: String,
}

/// What removing a passkey did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Done,
    NotFound,
    /// It is the last passkey of a passkey-only user.
    LastOfPasskeyOnly,
}

impl Store {
    /// The user's WebAuthn id: random, never shown, fixed for the account.
    pub fn webauthn_id(&self, user_id: i64) -> anyhow::Result<Vec<u8>> {
        self.with(|c| c.query_row("SELECT webauthn_id FROM users WHERE id = ?1", [user_id], |r| r.get(0)))
    }

    /// The user's passkeys as `webauthn-rs` stored them (JSON).
    pub fn passkey_credentials(&self, user_id: i64) -> anyhow::Result<Vec<String>> {
        self.with(|c| {
            c.prepare("SELECT credential FROM passkeys WHERE user_id = ?1")?
                .query_map([user_id], |r| r.get(0))?
                .collect()
        })
    }

    /// Credential ids of the user's passkeys.
    pub fn passkey_credential_ids(&self, user_id: i64) -> anyhow::Result<Vec<Vec<u8>>> {
        self.with(|c| {
            c.prepare("SELECT credential_id FROM passkeys WHERE user_id = ?1")?
                .query_map([user_id], |r| r.get(0))?
                .collect()
        })
    }

    /// Adds a passkey; `None` when that credential is registered already.
    pub fn add_passkey(
        &self,
        user_id: i64,
        credential_id: &[u8],
        name: &str,
        credential: &str,
    ) -> anyhow::Result<Option<Passkey>> {
        self.with(|c| {
            let now = now_ms();
            let added = c.execute(
                "INSERT INTO passkeys (user_id, credential_id, name, credential, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(credential_id) DO NOTHING",
                params![user_id, credential_id, name, credential, now],
            )?;
            Ok((added == 1).then(|| Passkey {
                id: c.last_insert_rowid(),
                name: name.to_owned(),
                created_at: now,
                last_used_at: None,
            }))
        })
    }

    pub fn find_passkey(&self, credential_id: &[u8]) -> anyhow::Result<Option<StoredPasskey>> {
        self.with(|c| {
            c.query_row(
                "SELECT p.id, p.credential, u.webauthn_id, u.id, u.username, u.created_at FROM passkeys p
                 JOIN users u ON u.id = p.user_id WHERE p.credential_id = ?1",
                [credential_id],
                |r| {
                    Ok(StoredPasskey {
                        id: r.get(0)?,
                        credential: r.get(1)?,
                        webauthn_id: r.get(2)?,
                        user: redshell_protocol::User { id: r.get(3)?, username: r.get(4)?, created_at: r.get(5)? },
                    })
                },
            )
            .optional()
        })
    }

    /// Records a sign-in with passkey `id`, and its updated credential.
    pub fn passkey_used(&self, id: i64, credential: Option<&str>) -> anyhow::Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE passkeys SET last_used_at = ?2, credential = coalesce(?3, credential) WHERE id = ?1",
                params![id, now_ms(), credential],
            )
            .map(drop)
        })
    }

    pub fn passkeys(&self, user_id: i64) -> anyhow::Result<Vec<Passkey>> {
        self.with(|c| {
            c.prepare("SELECT id, name, created_at, last_used_at FROM passkeys WHERE user_id = ?1 ORDER BY created_at")?
                .query_map([user_id], |r| {
                    Ok(Passkey { id: r.get(0)?, name: r.get(1)?, created_at: r.get(2)?, last_used_at: r.get(3)? })
                })?
                .collect()
        })
    }

    /// Renames one of the user's passkeys; the renamed passkey, if found.
    pub fn rename_passkey(&self, user_id: i64, id: i64, name: &str) -> anyhow::Result<Option<Passkey>> {
        self.with(|c| {
            c.query_row(
                "UPDATE passkeys SET name = ?3 WHERE id = ?1 AND user_id = ?2
                 RETURNING id, name, created_at, last_used_at",
                params![id, user_id, name],
                |r| Ok(Passkey { id: r.get(0)?, name: r.get(1)?, created_at: r.get(2)?, last_used_at: r.get(3)? }),
            )
            .optional()
        })
    }

    /// Removes one of the user's passkeys, unless it is the last one and
    /// the user signs in with passkeys only.
    pub fn remove_passkey(&self, user_id: i64, id: i64) -> anyhow::Result<Removal> {
        self.with(|c| {
            let removed = c.execute(
                "DELETE FROM passkeys WHERE id = ?1 AND user_id = ?2 AND NOT (
                    (SELECT passkey_only FROM users WHERE id = ?2)
                    AND (SELECT COUNT(*) FROM passkeys WHERE user_id = ?2) <= 1)",
                params![id, user_id],
            )?;
            if removed == 1 {
                return Ok(Removal::Done);
            }
            let exists: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM passkeys WHERE id = ?1 AND user_id = ?2)",
                params![id, user_id],
                |r| r.get(0),
            )?;
            Ok(if exists { Removal::LastOfPasskeyOnly } else { Removal::NotFound })
        })
    }

    /// Turns passkey-only sign-in on or off; `false` when turning it on is
    /// refused because the user has no passkey.
    pub fn set_passkey_only(&self, user_id: i64, on: bool) -> anyhow::Result<bool> {
        self.with(|c| {
            let changed = c.execute(
                "UPDATE users SET passkey_only = ?2
                 WHERE id = ?1 AND (?2 = 0 OR EXISTS (SELECT 1 FROM passkeys WHERE user_id = ?1))",
                params![user_id, on],
            )?;
            Ok(changed == 1)
        })
    }

    /// Removes every passkey of the user and turns passkey-only off; how
    /// many there were.
    pub fn reset_passkeys(&self, user_id: i64) -> anyhow::Result<usize> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute("UPDATE users SET passkey_only = 0 WHERE id = ?1", [user_id])?;
            let removed = tx.execute("DELETE FROM passkeys WHERE user_id = ?1", [user_id])?;
            tx.commit()?;
            Ok(removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passkey_only_needs_a_passkey_and_keeps_the_last_one() {
        let store = Store::in_memory();
        let user = store.create_user("u", "h").unwrap().unwrap();
        assert_eq!(store.webauthn_id(user.id).unwrap().len(), 16);
        assert!(!store.set_passkey_only(user.id, true).unwrap(), "no passkey yet");

        let first = store.add_passkey(user.id, b"cred-1", "iPhone", "{}").unwrap().unwrap();
        assert!(store.add_passkey(user.id, b"cred-1", "again", "{}").unwrap().is_none());
        let second = store.add_passkey(user.id, b"cred-2", "YubiKey", "{}").unwrap().unwrap();
        assert!(store.set_passkey_only(user.id, true).unwrap());
        assert!(store.find_user("u").unwrap().unwrap().passkey_only);

        assert_eq!(store.remove_passkey(user.id, first.id).unwrap(), Removal::Done);
        assert_eq!(store.remove_passkey(user.id, second.id).unwrap(), Removal::LastOfPasskeyOnly);
        assert_eq!(store.remove_passkey(user.id + 1, second.id).unwrap(), Removal::NotFound, "not theirs");
        assert_eq!(store.rename_passkey(user.id, second.id, "Key").unwrap().unwrap().name, "Key");

        let found = store.find_passkey(b"cred-2").unwrap().unwrap();
        assert_eq!((found.user.id, found.webauthn_id.len()), (user.id, 16));
        store.passkey_used(found.id, Some("{\"n\":1}")).unwrap();
        assert!(store.passkeys(user.id).unwrap()[0].last_used_at.is_some());
        assert_eq!(store.find_passkey(b"cred-2").unwrap().unwrap().credential, "{\"n\":1}");

        assert_eq!(store.reset_passkeys(user.id).unwrap(), 1);
        assert!(!store.find_user("u").unwrap().unwrap().passkey_only);
        assert_eq!(store.passkey_credential_ids(user.id).unwrap().len(), 0);
    }
}
