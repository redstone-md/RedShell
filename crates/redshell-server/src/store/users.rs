//! Accounts.

use redshell_protocol::User;
use rusqlite::{OptionalExtension as _, Row, params};

use super::Store;
use crate::now_ms;

/// A user with the password hash, which never leaves the server.
#[derive(Debug, Clone)]
pub struct UserRecord {
    pub user: User,
    pub password_hash: String,
    /// Password sign-in is off: passkeys only.
    pub passkey_only: bool,
}

fn record(row: &Row) -> rusqlite::Result<UserRecord> {
    Ok(UserRecord {
        user: user(row)?,
        password_hash: row.get("password_hash")?,
        passkey_only: row.get("passkey_only")?,
    })
}

const SELECT_RECORD: &str = "SELECT id, username, created_at, password_hash, passkey_only FROM users";

fn user(row: &Row) -> rusqlite::Result<User> {
    Ok(User { id: row.get("id")?, username: row.get("username")?, created_at: row.get("created_at")? })
}

impl Store {
    pub fn user_count(&self) -> anyhow::Result<i64> {
        self.with(|c| c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)))
    }

    /// Creates a user; `None` when the name is taken (names ignore case).
    pub fn create_user(&self, username: &str, password_hash: &str) -> anyhow::Result<Option<User>> {
        self.with(|c| {
            let now = now_ms();
            let inserted = c.execute(
                "INSERT INTO users (username, password_hash, created_at, password_changed_at, webauthn_id)
                 VALUES (?1, ?2, ?3, ?3, randomblob(16)) ON CONFLICT(username) DO NOTHING",
                params![username, password_hash, now],
            )?;
            Ok((inserted == 1).then(|| User {
                id: c.last_insert_rowid(),
                username: username.to_owned(),
                created_at: now,
            }))
        })
    }

    pub fn find_user(&self, username: &str) -> anyhow::Result<Option<UserRecord>> {
        self.with(|c| c.query_row(&format!("{SELECT_RECORD} WHERE username = ?1"), [username], record).optional())
    }

    pub fn user_by_id(&self, id: i64) -> anyhow::Result<Option<UserRecord>> {
        self.with(|c| c.query_row(&format!("{SELECT_RECORD} WHERE id = ?1"), [id], record).optional())
    }

    pub fn users(&self) -> anyhow::Result<Vec<User>> {
        self.with(|c| {
            c.prepare("SELECT id, username, created_at FROM users ORDER BY username")?.query_map([], user)?.collect()
        })
    }

    pub fn set_password(&self, user_id: i64, password_hash: &str) -> anyhow::Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE users SET password_hash = ?2, password_changed_at = ?3 WHERE id = ?1",
                params![user_id, password_hash, now_ms()],
            )
            .map(drop)
        })
    }

    /// Removes a user with its browser sessions and devices.
    pub fn remove_user(&self, username: &str) -> anyhow::Result<bool> {
        self.with(|c| Ok(c.execute("DELETE FROM users WHERE username = ?1", [username])? == 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_ignoring_case() {
        let store = Store::in_memory();
        let alice = store.create_user("Alice", "h1").unwrap().unwrap();
        assert!(store.create_user("alice", "h2").unwrap().is_none());
        let found = store.find_user("ALICE").unwrap().unwrap();
        assert_eq!((found.user.id, found.password_hash.as_str()), (alice.id, "h1"));
        store.set_password(alice.id, "h3").unwrap();
        assert_eq!(store.user_by_id(alice.id).unwrap().unwrap().password_hash, "h3");
        assert_eq!(store.user_count().unwrap(), 1);
        assert!(store.remove_user("alice").unwrap());
        assert!(store.users().unwrap().is_empty());
    }
}
