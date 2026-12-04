//! The server's SQLite database: accounts, credentials, passkeys, push
//! subscriptions, the audit log and session metadata.
//!
//! Secrets are never stored: passwords as Argon2id hashes, browser sessions
//! and device tokens as the SHA-256 of 256-bit random tokens. The schema is
//! versioned with `PRAGMA user_version`; each entry of [`MIGRATIONS`] runs
//! once.

mod audit;
mod credentials;
mod passkeys;
mod push;
mod sessions;
mod users;

use std::path::Path;

use anyhow::Context as _;
use parking_lot::Mutex;
use rusqlite::Connection;

pub use audit::AuditEvent;
pub use credentials::Credential;
pub use passkeys::Removal;
pub use push::PushSubscription;
pub use sessions::SessionRow;

/// Schema changes, oldest first. `user_version` counts those applied.
const MIGRATIONS: &[&str] = &[
    // 1: accounts, browser sessions, device tokens, the audit log, sessions.
    "CREATE TABLE users (
        id                  INTEGER PRIMARY KEY,
        username            TEXT NOT NULL UNIQUE COLLATE NOCASE,
        password_hash       TEXT NOT NULL,
        created_at          INTEGER NOT NULL,
        password_changed_at INTEGER NOT NULL
    );
    CREATE TABLE browser_sessions (
        id           INTEGER PRIMARY KEY,
        user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        token_hash   BLOB NOT NULL UNIQUE,
        created_at   INTEGER NOT NULL,
        last_seen_at INTEGER NOT NULL,
        expires_at   INTEGER NOT NULL,
        last_ip      TEXT,
        user_agent   TEXT
    );
    CREATE TABLE devices (
        id           INTEGER PRIMARY KEY,
        user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        name         TEXT NOT NULL,
        token_hash   BLOB NOT NULL UNIQUE,
        created_at   INTEGER NOT NULL,
        last_seen_at INTEGER NOT NULL,
        last_ip      TEXT
    );
    CREATE TABLE audit_log (
        id       INTEGER PRIMARY KEY,
        at       INTEGER NOT NULL,
        event    TEXT NOT NULL,
        user_id  INTEGER,
        username TEXT,
        ip       TEXT,
        detail   TEXT
    );
    CREATE INDEX audit_log_at ON audit_log(at);
    CREATE TABLE sessions (
        id         TEXT PRIMARY KEY,
        kind       TEXT NOT NULL,
        profile    TEXT,
        command    TEXT NOT NULL,
        cwd        TEXT,
        created_by INTEGER,
        created_at INTEGER NOT NULL,
        ended_at   INTEGER,
        exit_code  INTEGER
    );",
    // 2: a readable name for each browser session, from its User-Agent.
    "ALTER TABLE browser_sessions ADD COLUMN name TEXT NOT NULL DEFAULT 'Browser';",
    // 3: passkeys, each user's WebAuthn id and passkey-only sign-in.
    "ALTER TABLE users ADD COLUMN webauthn_id BLOB;
    UPDATE users SET webauthn_id = randomblob(16);
    CREATE UNIQUE INDEX users_webauthn_id ON users(webauthn_id);
    ALTER TABLE users ADD COLUMN passkey_only INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE passkeys (
        id            INTEGER PRIMARY KEY,
        user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        credential_id BLOB NOT NULL UNIQUE,
        name          TEXT NOT NULL,
        credential    TEXT NOT NULL,
        created_at    INTEGER NOT NULL,
        last_used_at  INTEGER
    );
    CREATE INDEX passkeys_user ON passkeys(user_id);",
    // 4: push subscriptions, one per browser session, and the server's own keys (VAPID).
    "CREATE TABLE push_subscriptions (
        id                 INTEGER PRIMARY KEY,
        browser_session_id INTEGER NOT NULL UNIQUE REFERENCES browser_sessions(id) ON DELETE CASCADE,
        user_id            INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        endpoint           TEXT NOT NULL UNIQUE,
        p256dh             BLOB NOT NULL,
        auth               BLOB NOT NULL,
        events             TEXT NOT NULL,
        created_at         INTEGER NOT NULL
    );
    CREATE TABLE server_keys (
        name  TEXT PRIMARY KEY,
        value BLOB NOT NULL
    );",
];

/// Thread-safe handle to the database. Queries are short, so callers on
/// async tasks run them inline.
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(mut conn: Connection) -> anyhow::Result<Self> {
        // The `user` CLI may write while the server runs.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        migrate(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn with<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> anyhow::Result<R> {
        Ok(f(&self.conn.lock())?)
    }
}

fn migrate(conn: &mut Connection) -> anyhow::Result<()> {
    let applied: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (version, sql) in MIGRATIONS.iter().enumerate().skip(applied) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migrating the server database to version {}", version + 1))?;
        tx.pragma_update(None, "user_version", version + 1)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_database_keeps_its_accounts() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute_batch(
            "INSERT INTO users (username, password_hash, created_at, password_changed_at) VALUES ('old', 'h', 1, 1);
             INSERT INTO browser_sessions (user_id, token_hash, created_at, last_seen_at, expires_at)
                VALUES (1, x'01', 1, 1, 9999999999999);",
        )
        .unwrap();
        let store = Store::init(conn).unwrap();
        let old = store.find_user("old").unwrap().unwrap();
        assert!(!old.passkey_only);
        assert_eq!(store.webauthn_id(old.user.id).unwrap().len(), 16, "given a WebAuthn id");
        assert_eq!(store.browser_sessions(old.user.id).unwrap()[0].name, "Browser");
        let new = store.create_user("new", "h").unwrap().unwrap();
        assert_ne!(store.webauthn_id(new.id).unwrap(), store.webauthn_id(old.user.id).unwrap());
    }

    #[test]
    fn migrations_run_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        Store::open(&path).unwrap();
        let store = Store::open(&path).unwrap();
        let version: usize = store.with(|c| c.query_row("PRAGMA user_version", [], |r| r.get(0))).unwrap();
        assert_eq!(version, MIGRATIONS.len());
    }
}
