//! Browser sessions (cookies) and devices (bearer tokens), found by the
//! SHA-256 of their token.

use redshell_protocol::{BrowserSession, Device, User};
use rusqlite::{OptionalExtension as _, params};

use super::Store;
use crate::now_ms;

/// One way a user is signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Credential {
    Browser(i64),
    Device(i64),
}

impl Credential {
    fn table(self) -> &'static str {
        match self {
            Self::Browser(_) => "browser_sessions",
            Self::Device(_) => "devices",
        }
    }

    fn id(self) -> i64 {
        match self {
            Self::Browser(id) | Self::Device(id) => id,
        }
    }

    /// The same kind of credential with row `id`.
    fn with_id(self, id: i64) -> Self {
        match self {
            Self::Browser(_) => Self::Browser(id),
            Self::Device(_) => Self::Device(id),
        }
    }
}

/// What a sign-in was made with. A paired device counts as made with what
/// the browser that approved it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInMethod {
    Password,
    Passkey,
}

impl SignInMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Passkey => "passkey",
        }
    }

    fn from_str(text: &str) -> Self {
        if text == "passkey" { Self::Passkey } else { Self::Password }
    }
}

/// Who a token belongs to.
#[derive(Debug, Clone)]
pub struct TokenOwner {
    pub credential: Credential,
    pub user: User,
    pub last_seen_at: i64,
    /// When a browser session ends; `None` for a device.
    pub expires_at: Option<i64>,
    /// The device's name, or the browser's (`Safari on iPhone`).
    pub name: String,
    /// When it last proved who it is: signed in with a password or passkey,
    /// or re-authenticated. `None` for a paired device until it does.
    pub reauth_at: Option<i64>,
    pub signed_in_with: SignInMethod,
}

impl Store {
    pub fn create_browser_session(
        &self,
        user_id: i64,
        token_hash: &[u8],
        expires_at: i64,
        ip: &str,
        user_agent: Option<&str>,
        name: &str,
    ) -> anyhow::Result<Credential> {
        self.with(|c| {
            c.execute(
                "INSERT INTO browser_sessions
                    (user_id, token_hash, created_at, last_seen_at, expires_at, last_ip, user_agent, name)
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7)",
                params![user_id, token_hash, now_ms(), expires_at, ip, user_agent, name],
            )?;
            Ok(Credential::Browser(c.last_insert_rowid()))
        })
    }

    pub fn create_device(&self, user_id: i64, name: &str, token_hash: &[u8], ip: &str) -> anyhow::Result<Credential> {
        self.with(|c| {
            c.execute(
                "INSERT INTO devices (user_id, name, token_hash, created_at, last_seen_at, last_ip)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                params![user_id, name, token_hash, now_ms(), ip],
            )?;
            Ok(Credential::Device(c.last_insert_rowid()))
        })
    }

    /// The owner of a live browser session (`device = false`) or device token.
    pub fn find_token(&self, device: bool, token_hash: &[u8]) -> anyhow::Result<Option<TokenOwner>> {
        let (table, expires, live) =
            if device { ("devices", "NULL", "1") } else { ("browser_sessions", "t.expires_at", "t.expires_at > ?2") };
        let sql = format!(
            "SELECT t.id, t.last_seen_at, u.id, u.username, u.created_at, t.name, {expires}, t.reauth_at, t.signed_in_with
             FROM {table} t
             JOIN users u ON u.id = t.user_id WHERE t.token_hash = ?1 AND {live}"
        );
        self.with(|c| {
            let mut stmt = c.prepare_cached(&sql)?;
            let params = if device { params![token_hash] } else { params![token_hash, now_ms()] };
            stmt.query_row(params, |r| {
                let id = r.get(0)?;
                Ok(TokenOwner {
                    credential: if device { Credential::Device(id) } else { Credential::Browser(id) },
                    last_seen_at: r.get(1)?,
                    user: User { id: r.get(2)?, username: r.get(3)?, created_at: r.get(4)? },
                    name: r.get(5)?,
                    expires_at: r.get(6)?,
                    reauth_at: r.get(7)?,
                    signed_in_with: SignInMethod::from_str(&r.get::<_, String>(8)?),
                })
            })
            .optional()
        })
    }

    /// Records use of a credential; a browser session also gets `expires_at`.
    pub fn touch(&self, credential: Credential, ip: &str, expires_at: Option<i64>) -> anyhow::Result<()> {
        self.with(|c| {
            let sql = format!(
                "UPDATE {} SET last_seen_at = ?2, last_ip = ?3{} WHERE id = ?1",
                credential.table(),
                if expires_at.is_some() { ", expires_at = ?4" } else { "" }
            );
            match expires_at {
                Some(expires) => c.execute(&sql, params![credential.id(), now_ms(), ip, expires]),
                None => c.execute(&sql, params![credential.id(), now_ms(), ip]),
            }
            .map(drop)
        })
    }

    /// Records how a new sign-in was made, and when it proved who it is
    /// (`None` for a paired device, which proved nothing itself).
    pub fn issued(&self, credential: Credential, with: SignInMethod, reauth_at: Option<i64>) -> anyhow::Result<()> {
        let sql = format!("UPDATE {} SET signed_in_with = ?2, reauth_at = ?3 WHERE id = ?1", credential.table());
        self.with(|c| c.execute(&sql, params![credential.id(), with.as_str(), reauth_at]).map(drop))
    }

    /// Ends the user's sign-ins made with the password, but `keep`; those
    /// ended.
    pub fn revoke_password_sign_ins(&self, user_id: i64, keep: Credential) -> anyhow::Result<Vec<Credential>> {
        self.with(|c| {
            let mut revoked = Vec::new();
            for kind in [Credential::Browser(0), Credential::Device(0)] {
                let table = kind.table();
                let kept = if keep.table() == table { keep.id() } else { -1 };
                let sql = format!(
                    "DELETE FROM {table} WHERE user_id = ?1 AND signed_in_with = 'password' AND id != ?2 RETURNING id"
                );
                let ids = c
                    .prepare(&sql)?
                    .query_map(params![user_id, kept], |r| r.get(0))?
                    .collect::<Result<Vec<i64>, _>>()?;
                revoked.extend(ids.into_iter().map(|id| kind.with_id(id)));
            }
            Ok(revoked)
        })
    }

    /// Records that `credential` just proved who it is.
    pub fn stamp_reauth(&self, credential: Credential, at: i64) -> anyhow::Result<()> {
        let sql = format!("UPDATE {} SET reauth_at = ?2 WHERE id = ?1", credential.table());
        self.with(|c| c.execute(&sql, params![credential.id(), at]).map(drop))
    }

    pub fn browser_sessions(&self, user_id: i64) -> anyhow::Result<Vec<BrowserSession>> {
        self.with(|c| {
            c.prepare(
                "SELECT id, created_at, last_seen_at, expires_at, last_ip, user_agent, name FROM browser_sessions
                 WHERE user_id = ?1 AND expires_at > ?2 ORDER BY last_seen_at DESC",
            )?
            .query_map(params![user_id, now_ms()], |r| {
                Ok(BrowserSession {
                    id: r.get(0)?,
                    name: r.get(6)?,
                    created_at: r.get(1)?,
                    last_seen_at: r.get(2)?,
                    expires_at: r.get(3)?,
                    last_ip: r.get(4)?,
                    user_agent: r.get(5)?,
                    current: false,
                })
            })?
            .collect()
        })
    }

    pub fn devices(&self, user_id: i64) -> anyhow::Result<Vec<Device>> {
        self.with(|c| {
            c.prepare(
                "SELECT id, name, created_at, last_seen_at, last_ip FROM devices
                 WHERE user_id = ?1 ORDER BY last_seen_at DESC",
            )?
            .query_map([user_id], |r| {
                Ok(Device {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    created_at: r.get(2)?,
                    last_seen_at: r.get(3)?,
                    last_ip: r.get(4)?,
                    current: false,
                })
            })?
            .collect()
        })
    }

    /// Whether `credential`, with the token whose hash is `token_hash`, still
    /// signs `user_id` in (not revoked, not expired). The hash makes sure it
    /// is the same row, not a later one that got the same id.
    pub fn credential_live(&self, user_id: i64, credential: Credential, token_hash: &[u8]) -> anyhow::Result<bool> {
        let sql =
            format!("SELECT COUNT(*) FROM {} WHERE id = ?1 AND user_id = ?2 AND token_hash = ?3", credential.table());
        let (sql, now) = match credential {
            Credential::Browser(_) => (sql + " AND expires_at > ?4", Some(now_ms())),
            Credential::Device(_) => (sql, None),
        };
        self.with(|c| {
            let count: i64 = match now {
                Some(now) => c.query_row(&sql, params![credential.id(), user_id, token_hash, now], |r| r.get(0))?,
                None => c.query_row(&sql, params![credential.id(), user_id, token_hash], |r| r.get(0))?,
            };
            Ok(count == 1)
        })
    }

    /// Signs `user_id` out of one credential; `false` when it is not theirs.
    pub fn revoke(&self, user_id: i64, credential: Credential) -> anyhow::Result<bool> {
        self.with(|c| {
            let sql = format!("DELETE FROM {} WHERE id = ?1 AND user_id = ?2", credential.table());
            Ok(c.execute(&sql, params![credential.id(), user_id])? == 1)
        })
    }

    /// Signs `user_id` out everywhere but `keep`.
    pub fn revoke_all_except(&self, user_id: i64, keep: Option<Credential>) -> anyhow::Result<()> {
        self.with(|c| {
            for table in ["browser_sessions", "devices"] {
                let kept = keep.filter(|k| k.table() == table).map_or(-1, Credential::id);
                c.execute(&format!("DELETE FROM {table} WHERE user_id = ?1 AND id != ?2"), params![user_id, kept])?;
            }
            Ok(())
        })
    }

    pub fn prune_expired_sessions(&self) -> anyhow::Result<()> {
        self.with(|c| c.execute("DELETE FROM browser_sessions WHERE expires_at <= ?1", [now_ms()]).map(drop))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_to_passkeys_ends_password_sign_ins() {
        let store = Store::in_memory();
        let user = store.create_user("u", "h").unwrap().unwrap();
        let other = store.create_user("v", "h").unwrap().unwrap();
        let later = now_ms() + 60_000;
        let current = store.create_browser_session(user.id, b"a", later, "ip", None, "Safari").unwrap();
        let password = store.create_browser_session(user.id, b"b", later, "ip", None, "Firefox").unwrap();
        let passkey = store.create_browser_session(user.id, b"c", later, "ip", None, "Chrome").unwrap();
        store.issued(passkey, SignInMethod::Passkey, Some(1)).unwrap();
        let desk = store.create_device(user.id, "desk", b"d", "ip").unwrap();
        let theirs = store.create_device(other.id, "theirs", b"e", "ip").unwrap();
        assert_eq!(store.find_token(false, b"c").unwrap().unwrap().signed_in_with, SignInMethod::Passkey);

        let mut revoked = store.revoke_password_sign_ins(user.id, current).unwrap();
        revoked.sort_by_key(|c| format!("{c:?}"));
        assert_eq!(revoked, [password, desk]);
        assert!(store.credential_live(user.id, current, b"a").unwrap(), "the one making the change stays");
        assert!(store.credential_live(user.id, passkey, b"c").unwrap());
        assert!(store.credential_live(other.id, theirs, b"e").unwrap());
    }

    #[test]
    fn tokens_resolve_to_their_owner_until_revoked() {
        let store = Store::in_memory();
        let user = store.create_user("u", "h").unwrap().unwrap();
        let browser =
            store.create_browser_session(user.id, b"b", now_ms() + 60_000, "1.2.3.4", None, "Safari").unwrap();
        let device = store.create_device(user.id, "laptop", b"d", "::1").unwrap();
        store.create_browser_session(user.id, b"old", now_ms() - 1, "1.2.3.4", None, "Safari").unwrap();

        assert_eq!(store.find_token(false, b"b").unwrap().unwrap().credential, browser);
        assert_eq!(store.find_token(true, b"d").unwrap().unwrap().user.username, "u");
        assert_eq!(store.find_token(false, b"b").unwrap().unwrap().name, "Safari");
        assert!(store.find_token(true, b"b").unwrap().is_none(), "a cookie is not a device token");
        assert!(store.find_token(false, b"old").unwrap().is_none(), "expired");
        assert_eq!(store.browser_sessions(user.id).unwrap().len(), 1);

        store.touch(browser, "5.6.7.8", Some(now_ms() + 120_000)).unwrap();
        assert_eq!(store.browser_sessions(user.id).unwrap()[0].last_ip.as_deref(), Some("5.6.7.8"));

        assert!(store.credential_live(user.id, device, b"d").unwrap());
        assert!(!store.credential_live(user.id + 1, device, b"d").unwrap());
        assert!(!store.credential_live(user.id, device, b"other").unwrap(), "another token");
        assert!(!store.revoke(user.id + 1, device).unwrap(), "only the owner revokes");
        store.revoke_all_except(user.id, Some(device)).unwrap();
        assert!(store.find_token(false, b"b").unwrap().is_none());
        assert!(!store.credential_live(user.id, browser, b"b").unwrap());
        assert!(store.revoke(user.id, device).unwrap());
        assert!(store.devices(user.id).unwrap().is_empty());
    }
}
