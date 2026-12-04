//! Web Push (`/api/push/*`) and the message a service worker receives.

use serde::{Deserialize, Serialize};

use crate::session::EventKind;

/// `GET /api/push/key`: the server's VAPID key, the
/// `applicationServerKey` for `pushManager.subscribe()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushKey {
    /// Uncompressed P-256 point, base64url.
    pub vapid_public_key: String,
}

/// `POST /api/push/subscriptions`: this browser's subscription, as
/// `PushSubscription.toJSON()` gives it, and the events it wants (every
/// kind when absent). It replaces the browser session's earlier one, and
/// goes when the session signs out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushSubscribeRequest {
    /// The push service's URL; only `https` on the default port, to a
    /// public host, is accepted.
    pub endpoint: String,
    pub keys: PushSubscriptionKeys,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub events: Option<Vec<PushEvent>>,
}

/// The browser's keys for encrypting to it (RFC 8291), base64url.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

/// `PUT /api/push/subscriptions`: what one of the user's subscriptions is
/// sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushEventsRequest {
    pub endpoint: String,
    pub events: Vec<PushEvent>,
}

/// `DELETE /api/push/subscriptions` and `POST /api/push/test`: one of the
/// user's subscriptions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushEndpoint {
    pub endpoint: String,
}

/// `GET /api/push/subscriptions`: the user's subscriptions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushSubscriptionInfo {
    pub endpoint: String,
    pub events: Vec<PushEvent>,
    pub created_at: i64,
    /// The browser making this request.
    pub current: bool,
}

/// What a subscription can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PushEvent {
    /// An agent asks for permission.
    ApprovalRequested,
    /// An agent waits for the user to type.
    NeedsInput,
    /// An agent finished its turn.
    Finished,
    /// A program exited with an error.
    Failed,
    /// A program asked for a notification (OSC 9 / OSC 777).
    Notification,
}

impl PushEvent {
    pub const ALL: [PushEvent; 5] =
        [Self::ApprovalRequested, Self::NeedsInput, Self::Finished, Self::Failed, Self::Notification];
}

/// The JSON a push message carries, for the service worker. Nobody is sent
/// one for a session they typed into in the last 30 seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushPayload {
    pub title: String,
    pub body: String,
    /// The session it is about, for the link `/s/<session>`; `null` for a
    /// test message.
    pub session: Option<String>,
    /// What happened; `null` for a test message.
    pub kind: Option<EventKind>,
    /// Same for every message about a session, so a newer one replaces the
    /// older notification.
    pub tag: String,
    /// Alert again when replacing a notification (approvals and questions).
    pub renotify: bool,
    /// Where to go on a tap: `/s/<session>`, or `/`.
    pub url: String,
    pub at: i64,
}
