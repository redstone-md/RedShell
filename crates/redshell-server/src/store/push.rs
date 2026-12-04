//! Push subscriptions, one per browser session and gone with it, each with
//! the events it wants; and the server's own keys (VAPID).

use redshell_protocol::{PushEvent, PushSubscriptionInfo};
use rusqlite::{OptionalExtension as _, params};

use super::Store;
use crate::now_ms;

/// Where a browser receives pushes: the push service's endpoint and the
/// browser's keys for encrypting to it (RFC 8291).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushSubscription {
    pub id: i64,
    pub user_id: i64,
    pub endpoint: String,
    /// The browser's P-256 public key, uncompressed.
    pub p256dh: Vec<u8>,
    /// The 16-byte authentication secret.
    pub auth: Vec<u8>,
    pub events: Vec<PushEvent>,
}

impl Store {
    /// Sets the subscription of browser session `browser_id`, replacing its
    /// earlier one and the user's other holder of the endpoint. `false` when
    /// another user holds that endpoint.
    pub fn set_push_subscription(
        &self,
        user_id: i64,
        browser_id: i64,
        endpoint: &str,
        (p256dh, auth): (&[u8], &[u8]),
        events: &[PushEvent],
    ) -> anyhow::Result<bool> {
        let events = serde_json::to_string(events)?;
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM push_subscriptions WHERE browser_session_id = ?1 OR (endpoint = ?2 AND user_id = ?3)",
                params![browser_id, endpoint, user_id],
            )?;
            let added = tx.execute(
                "INSERT INTO push_subscriptions (browser_session_id, user_id, endpoint, p256dh, auth, events, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(endpoint) DO NOTHING",
                params![browser_id, user_id, endpoint, p256dh, auth, events, now_ms()],
            )?;
            tx.commit()?;
            Ok(added == 1)
        })
    }

    /// Changes what the user's subscription at `endpoint` is sent; `false`
    /// when the user has none there.
    pub fn set_push_events(&self, user_id: i64, endpoint: &str, events: &[PushEvent]) -> anyhow::Result<bool> {
        let events = serde_json::to_string(events)?;
        self.with(|c| {
            let sql = "UPDATE push_subscriptions SET events = ?3 WHERE user_id = ?1 AND endpoint = ?2";
            Ok(c.execute(sql, params![user_id, endpoint, events])? == 1)
        })
    }

    /// Removes the user's subscription at `endpoint`; `false` when there is
    /// none.
    pub fn remove_push_subscription(&self, user_id: i64, endpoint: &str) -> anyhow::Result<bool> {
        self.with(|c| {
            let sql = "DELETE FROM push_subscriptions WHERE user_id = ?1 AND endpoint = ?2";
            Ok(c.execute(sql, params![user_id, endpoint])? == 1)
        })
    }

    /// Forgets a subscription its push service no longer knows.
    pub fn drop_push_subscription(&self, id: i64) -> anyhow::Result<()> {
        self.with(|c| c.execute("DELETE FROM push_subscriptions WHERE id = ?1", [id]).map(drop))
    }

    /// The user's subscriptions; `browser_id` marks the current one.
    pub fn user_push_subscriptions(
        &self,
        user_id: i64,
        browser_id: Option<i64>,
    ) -> anyhow::Result<Vec<PushSubscriptionInfo>> {
        self.with(|c| {
            c.prepare(
                "SELECT endpoint, events, created_at, browser_session_id FROM push_subscriptions
                 WHERE user_id = ?1 ORDER BY created_at",
            )?
            .query_map([user_id], |r| {
                Ok(PushSubscriptionInfo {
                    endpoint: r.get(0)?,
                    events: events(r.get(1)?),
                    created_at: r.get(2)?,
                    current: browser_id == Some(r.get(3)?),
                })
            })?
            .collect()
        })
    }

    /// The user's subscription at `endpoint`.
    pub fn push_subscription(&self, user_id: i64, endpoint: &str) -> anyhow::Result<Option<PushSubscription>> {
        self.with(|c| {
            c.query_row(&format!("{SELECT} WHERE p.user_id = ?1 AND p.endpoint = ?2"), params![user_id, endpoint], row)
                .optional()
        })
    }

    /// Every subscription of a live browser session.
    pub fn push_subscriptions(&self) -> anyhow::Result<Vec<PushSubscription>> {
        self.with(|c| {
            let sql =
                format!("{SELECT} JOIN browser_sessions b ON b.id = p.browser_session_id WHERE b.expires_at > ?1");
            c.prepare(&sql)?.query_map([now_ms()], row)?.collect()
        })
    }

    /// A key the server made for itself, such as the VAPID key.
    pub fn server_key(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        self.with(|c| c.query_row("SELECT value FROM server_keys WHERE name = ?1", [name], |r| r.get(0)).optional())
    }

    pub fn set_server_key(&self, name: &str, value: &[u8]) -> anyhow::Result<()> {
        self.with(|c| {
            c.execute("INSERT OR REPLACE INTO server_keys (name, value) VALUES (?1, ?2)", params![name, value])
                .map(drop)
        })
    }
}

const SELECT: &str = "SELECT p.id, p.user_id, p.endpoint, p.p256dh, p.auth, p.events FROM push_subscriptions p";

fn row(r: &rusqlite::Row) -> rusqlite::Result<PushSubscription> {
    Ok(PushSubscription {
        id: r.get(0)?,
        user_id: r.get(1)?,
        endpoint: r.get(2)?,
        p256dh: r.get(3)?,
        auth: r.get(4)?,
        events: events(r.get(5)?),
    })
}

/// Stored events; unknown ones (from a newer version) are skipped.
fn events(json: String) -> Vec<PushEvent> {
    let values: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap_or_default();
    values.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Credential;

    #[test]
    fn subscriptions_follow_their_browser_session() {
        let store = Store::in_memory();
        let user = store.create_user("u", "h").unwrap().unwrap();
        let browser = |token: &[u8]| {
            let Credential::Browser(id) =
                store.create_browser_session(user.id, token, now_ms() + 60_000, "ip", None, "Browser").unwrap()
            else {
                unreachable!()
            };
            id
        };
        let (first, second) = (browser(b"a"), browser(b"b"));
        let keys = (&b"key"[..], &b"auth"[..]);
        store.set_push_subscription(user.id, first, "https://push.example/a", keys, &PushEvent::ALL).unwrap();
        store.set_push_subscription(user.id, first, "https://push.example/b", keys, &PushEvent::ALL).unwrap();
        store.set_push_subscription(user.id, second, "https://push.example/c", keys, &[PushEvent::Finished]).unwrap();
        let all = store.push_subscriptions().unwrap();
        assert_eq!(all.len(), 2, "one per browser session");
        let mine = store.user_push_subscriptions(user.id, Some(first)).unwrap();
        assert_eq!((mine[0].endpoint.as_str(), mine[0].current), ("https://push.example/b", true));

        let other = store.create_user("v", "h").unwrap().unwrap();
        let Credential::Browser(theirs) =
            store.create_browser_session(other.id, b"c", now_ms() + 60_000, "ip", None, "Browser").unwrap()
        else {
            unreachable!()
        };
        let taken = store.set_push_subscription(other.id, theirs, "https://push.example/b", keys, &[]).unwrap();
        assert!(!taken, "another user's endpoint stays theirs");
        assert!(store.set_push_events(user.id, "https://push.example/b", &[PushEvent::Failed]).unwrap());
        assert!(!store.set_push_events(user.id + 1, "https://push.example/b", &[]).unwrap(), "not theirs");
        let found = store.push_subscription(user.id, "https://push.example/b").unwrap().unwrap();
        assert_eq!(found.events, [PushEvent::Failed]);

        store.revoke(user.id, Credential::Browser(first)).unwrap();
        assert_eq!(store.push_subscriptions().unwrap().len(), 1, "signing out drops it");
        assert!(store.remove_push_subscription(user.id, "https://push.example/c").unwrap());
        assert!(store.push_subscriptions().unwrap().is_empty());
    }

    #[test]
    fn server_keys_persist() {
        let store = Store::in_memory();
        assert_eq!(store.server_key("vapid").unwrap(), None);
        store.set_server_key("vapid", b"k").unwrap();
        assert_eq!(store.server_key("vapid").unwrap().as_deref(), Some(&b"k"[..]));
    }
}
