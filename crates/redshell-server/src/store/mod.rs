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
use std::sync::atomic::AtomicI64;

use anyhow::Context as _;
use parking_lot::Mutex;
use rusqlite::Connection;

pub use audit::AuditEvent;
pub use credentials::{Credential, SignInMethod};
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
    // 5: ids of accounts, browser sessions and devices are never used twice
    // (AUTOINCREMENT), so nothing that kept an old id can take a new row for
    // it. SQLite cannot add that to a table: each is rebuilt and copied.
    "CREATE TABLE users_new (
        id                  INTEGER PRIMARY KEY AUTOINCREMENT,
        username            TEXT NOT NULL UNIQUE COLLATE NOCASE,
        password_hash       TEXT NOT NULL,
        created_at          INTEGER NOT NULL,
        password_changed_at INTEGER NOT NULL,
        webauthn_id         BLOB,
        passkey_only        INTEGER NOT NULL DEFAULT 0
    );
    INSERT INTO users_new (id, username, password_hash, created_at, password_changed_at, webauthn_id, passkey_only)
        SELECT id, username, password_hash, created_at, password_changed_at, webauthn_id, passkey_only FROM users;
    DROP TABLE users;
    ALTER TABLE users_new RENAME TO users;
    CREATE UNIQUE INDEX users_webauthn_id ON users(webauthn_id);
    CREATE TABLE browser_sessions_new (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        token_hash   BLOB NOT NULL UNIQUE,
        created_at   INTEGER NOT NULL,
        last_seen_at INTEGER NOT NULL,
        expires_at   INTEGER NOT NULL,
        last_ip      TEXT,
        user_agent   TEXT,
        name         TEXT NOT NULL DEFAULT 'Browser'
    );
    INSERT INTO browser_sessions_new
        (id, user_id, token_hash, created_at, last_seen_at, expires_at, last_ip, user_agent, name)
        SELECT id, user_id, token_hash, created_at, last_seen_at, expires_at, last_ip, user_agent, name
        FROM browser_sessions;
    DROP TABLE browser_sessions;
    ALTER TABLE browser_sessions_new RENAME TO browser_sessions;
    CREATE TABLE devices_new (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        name         TEXT NOT NULL,
        token_hash   BLOB NOT NULL UNIQUE,
        created_at   INTEGER NOT NULL,
        last_seen_at INTEGER NOT NULL,
        last_ip      TEXT
    );
    INSERT INTO devices_new (id, user_id, name, token_hash, created_at, last_seen_at, last_ip)
        SELECT id, user_id, name, token_hash, created_at, last_seen_at, last_ip FROM devices;
    DROP TABLE devices;
    ALTER TABLE devices_new RENAME TO devices;",
    // 6: when each sign-in last proved who it is (signing in, re-authenticating).
    "ALTER TABLE browser_sessions ADD COLUMN reauth_at INTEGER;
    ALTER TABLE devices ADD COLUMN reauth_at INTEGER;",
    // 7: how each sign-in was made, `password` or `passkey` (a paired device: how the browser
    // that approved it was), so that turning passkey-only on can end those made with the
    // password. Earlier ones are taken to be password sign-ins.
    "ALTER TABLE browser_sessions ADD COLUMN signed_in_with TEXT NOT NULL DEFAULT 'password';
    ALTER TABLE devices ADD COLUMN signed_in_with TEXT NOT NULL DEFAULT 'password';",
];

/// Thread-safe handle to the database. Queries are short, so callers on
/// async tasks run them inline.
pub struct Store {
    conn: Mutex<Connection>,
    /// When the audit log was last pruned (Unix ms).
    audit_pruned_at: AtomicI64,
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
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        migrate(&mut conn)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self { conn: Mutex::new(conn), audit_pruned_at: AtomicI64::new(0) })
    }

    fn with<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> anyhow::Result<R> {
        Ok(f(&self.conn.lock())?)
    }
}

/// Applies the migrations not applied yet, each in a transaction. Foreign
/// keys are off meanwhile (turn them on afterwards): rebuilding a table
/// drops the old one, which would otherwise delete every row referring to
/// it. Each migration must leave every reference intact, or it is undone.
fn migrate(conn: &mut Connection) -> anyhow::Result<()> {
    conn.pragma_update(None, "foreign_keys", false)?;
    let applied: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (version, sql) in MIGRATIONS.iter().enumerate().skip(applied) {
        let version = version + 1;
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migrating the server database to version {version}"))?;
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            anyhow::bail!("migrating the server database to version {version} broke a reference");
        }
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::now_ms;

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
    fn ids_are_never_reused_and_rebuilt_tables_keep_their_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        for (version, sql) in MIGRATIONS[..4].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", version + 1).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO users (id, username, password_hash, created_at, password_changed_at, webauthn_id, passkey_only)
                VALUES (1, 'a', 'h', 1, 1, x'01', 1), (2, 'b', 'h', 1, 1, x'02', 0);
             INSERT INTO browser_sessions (id, user_id, token_hash, created_at, last_seen_at, expires_at, name)
                VALUES (1, 1, x'a1', 1, 1, 9999999999999, 'Safari'), (2, 2, x'b1', 1, 1, 9999999999999, 'Firefox');
             INSERT INTO devices (id, user_id, name, token_hash, created_at, last_seen_at)
                VALUES (5, 1, 'laptop', x'a2', 1, 1);
             INSERT INTO passkeys (user_id, credential_id, name, credential, created_at) VALUES (1, x'c1', 'key', '{}', 1);
             INSERT INTO push_subscriptions (browser_session_id, user_id, endpoint, p256dh, auth, events, created_at)
                VALUES (1, 1, 'https://push.example/a', x'00', x'00', '[]', 1);",
        )
        .unwrap();
        let store = Store::init(conn).unwrap();

        let a = store.find_user("a").unwrap().unwrap();
        assert_eq!((a.user.id, a.passkey_only), (1, true));
        assert_eq!(store.webauthn_id(1).unwrap(), [1]);
        assert_eq!(store.find_token(false, &[0xa1]).unwrap().unwrap().name, "Safari");
        assert_eq!(store.find_token(true, &[0xa2]).unwrap().unwrap().credential, Credential::Device(5));
        assert_eq!(store.passkeys(1).unwrap().len(), 1);
        assert_eq!(store.push_subscriptions().unwrap().len(), 1, "still attached to its browser session");

        // A removed row's id stays used: the next one is new.
        assert!(store.revoke(2, Credential::Browser(2)).unwrap());
        let next = store.create_browser_session(2, b"b2", now_ms() + 60_000, "ip", None, "Firefox").unwrap();
        assert_eq!(next, Credential::Browser(3));
        assert!(store.remove_user("b").unwrap());
        assert_eq!(store.create_user("b", "h").unwrap().unwrap().id, 3, "id 2 is spent");
        assert_eq!(store.create_device(1, "pc", b"a3", "ip").unwrap(), Credential::Device(6));

        // References still hold: removing an account takes everything of it along.
        assert!(store.remove_user("a").unwrap());
        assert!(store.find_token(false, &[0xa1]).unwrap().is_none());
        assert!(store.find_token(true, &[0xa2]).unwrap().is_none());
        assert!(store.push_subscriptions().unwrap().is_empty());
        let passkeys: i64 = store.with(|c| c.query_row("SELECT COUNT(*) FROM passkeys", [], |r| r.get(0))).unwrap();
        assert_eq!(passkeys, 0);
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
