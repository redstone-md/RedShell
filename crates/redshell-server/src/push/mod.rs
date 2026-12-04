//! Web Push: tells subscribed browsers when a session wants attention,
//! also while the PWA is closed.
//!
//! The server signs with a VAPID key it makes on its first start. Each
//! browser session holds at most one subscription, which says what it
//! wants: approval requests, agents waiting for input or finished,
//! programs that exit with an error, OSC 9 / 777 notifications. Nobody is
//! sent a message about a session they typed into in the last
//! [`TYPING_QUIET`]: they are looking at it. A subscription the push
//! service no longer knows (404, 410) is dropped.

mod sender;
pub mod target;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use parking_lot::Mutex;
use redshell_protocol::{EventKind, PushEvent, PushPayload, PushSubscribeRequest, SessionEvent};
use tokio::sync::broadcast;
use web_push_native::jwt_simple::algorithms::ES256KeyPair;
use web_push_native::p256::PublicKey;

pub use sender::Delivery;
use sender::{AUTH_LEN, Sender};

use crate::bus::{Bus, BusEvent};
use crate::sessions::Sessions;
use crate::store::{PushSubscription, Store};
use crate::{now_ms, truncate};

/// A user who typed into a session this recently gets no push about it.
pub const TYPING_QUIET: Duration = Duration::from_secs(30);
/// Program notifications (OSC 9 / 777) of a session pushed at most this often.
const NOTIFICATION_QUIET: Duration = Duration::from_secs(10);
/// Longest title and body in a message; push services take about 4 KB.
const MAX_TITLE: usize = 120;
const MAX_BODY: usize = 400;

/// A browser's keys, decoded and checked.
pub struct SubscriptionKeys {
    pub p256dh: Vec<u8>,
    pub auth: Vec<u8>,
}

pub struct Push {
    sender: Sender,
    store: Arc<Store>,
    /// When each session last had a notification pushed, so a program
    /// printing OSC 9 in a loop does not flood phones.
    notified: Mutex<HashMap<String, Instant>>,
}

impl Push {
    /// Loads the VAPID key, making one on the first start. The VAPID
    /// subject is `public_url` when it is https.
    pub fn new(store: Arc<Store>, public_origin: Option<&str>) -> anyhow::Result<Self> {
        let key = match store.server_key("vapid")? {
            Some(bytes) => ES256KeyPair::from_bytes(&bytes)?,
            None => {
                let key = ES256KeyPair::generate();
                store.set_server_key("vapid", &key.to_bytes())?;
                key
            }
        };
        let contact = public_origin.filter(|o| o.starts_with("https://")).unwrap_or("mailto:redshell-server@localhost");
        Ok(Self { sender: Sender::new(key, contact.to_owned())?, store, notified: Mutex::default() })
    }

    /// The key browsers subscribe with (`applicationServerKey`).
    pub fn public_key(&self) -> String {
        self.sender.public_key()
    }

    /// Sends pushes for session events until the bus closes.
    pub fn spawn(self: Arc<Self>, bus: &Bus, sessions: Arc<Sessions>) -> tokio::task::JoinHandle<()> {
        let mut events = bus.subscribe();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(BusEvent::Event(event)) => self.notify(&sessions, &event),
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }

    /// Sends a test message to one subscription, waiting for the outcome.
    pub async fn test(&self, subscription: PushSubscription) -> Delivery {
        let payload = PushPayload {
            title: "RedShell".into(),
            body: "Notifications from this server reach this device.".into(),
            session: None,
            kind: None,
            tag: "test".into(),
            renotify: true,
            url: "/".into(),
            at: now_ms(),
        };
        let Ok(body) = serde_json::to_vec(&payload) else { return Delivery::Failed("encoding".into()) };
        let delivery = self.sender.send(&subscription, &body, true).await;
        self.settle(&subscription, &delivery);
        delivery
    }

    /// Pushes `event` to every subscription that wants it, unless its user
    /// is typing into that session.
    fn notify(self: &Arc<Self>, sessions: &Sessions, event: &SessionEvent) {
        let Some(wanted) = push_event(event) else { return };
        if wanted == PushEvent::Notification && !self.notification_due(&event.session) {
            return;
        }
        let Some(session) = sessions.get(&event.session) else { return };
        let info = session.info();
        let payload = payload(event, info.name.as_deref().unwrap_or(&info.title));
        let subscriptions = match self.store.push_subscriptions() {
            Ok(subscriptions) => subscriptions,
            Err(err) => return log::error!("reading push subscriptions: {err:#}"),
        };
        let Ok(body) = serde_json::to_vec(&payload) else { return };
        let body: Arc<[u8]> = body.into();
        for subscription in subscriptions {
            if !sends(&subscription, wanted, |user| session.typed_recently(user, TYPING_QUIET)) {
                continue;
            }
            let (this, body, urgent) = (self.clone(), body.clone(), payload.renotify);
            tokio::spawn(async move {
                let delivery = this.sender.send(&subscription, &body, urgent).await;
                this.settle(&subscription, &delivery);
            });
        }
    }

    /// Whether a program's notification may be pushed for `session` now:
    /// at most one per [`NOTIFICATION_QUIET`].
    fn notification_due(&self, session: &str) -> bool {
        let now = Instant::now();
        let mut notified = self.notified.lock();
        notified.retain(|_, at| now.duration_since(*at) < NOTIFICATION_QUIET);
        if notified.contains_key(session) {
            return false;
        }
        notified.insert(session.to_owned(), now);
        true
    }

    /// Drops a subscription that is gone; logs a failure.
    fn settle(&self, subscription: &PushSubscription, delivery: &Delivery) {
        match delivery {
            Delivery::Sent => {}
            Delivery::Gone => {
                log::info!("dropping a push subscription its service no longer knows");
                if let Err(err) = self.store.drop_push_subscription(subscription.id) {
                    log::error!("dropping a push subscription: {err:#}");
                }
            }
            // The endpoint is the browser's capability: it stays out of the log.
            Delivery::Failed(why) => log::warn!("a push message was not delivered: {why}"),
        }
    }
}

/// Checks a subscription from a browser: an endpoint the server may post
/// to, and keys of the right shape.
pub fn check_subscription(req: &PushSubscribeRequest) -> Result<SubscriptionKeys, String> {
    target::check_endpoint(&req.endpoint)?;
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok();
    let p256dh = decode(&req.keys.p256dh)
        .filter(|k| PublicKey::from_sec1_bytes(k).is_ok())
        .ok_or("the subscription's p256dh key is not a P-256 public key")?;
    let auth = decode(&req.keys.auth)
        .filter(|a| a.len() == AUTH_LEN)
        .ok_or("the subscription's auth secret is not 16 bytes")?;
    Ok(SubscriptionKeys { p256dh, auth })
}

/// Whether `subscription` is sent a `wanted` message: it asked for that
/// kind, and its user is not `typing` into the session.
fn sends(subscription: &PushSubscription, wanted: PushEvent, typing: impl Fn(i64) -> bool) -> bool {
    subscription.events.contains(&wanted) && !typing(subscription.user_id)
}

/// What kind of push `event` is; `None` for events never pushed (the
/// bell, a clean exit).
fn push_event(event: &SessionEvent) -> Option<PushEvent> {
    match event.kind {
        EventKind::ApprovalRequested => Some(PushEvent::ApprovalRequested),
        EventKind::NeedsInput => Some(PushEvent::NeedsInput),
        EventKind::Finished => Some(PushEvent::Finished),
        EventKind::Notification => Some(PushEvent::Notification),
        EventKind::Exited => match event.body.as_deref() {
            Some("0") | Some("unknown") | None => None,
            Some(_) => Some(PushEvent::Failed),
        },
        EventKind::Bell => None,
    }
}

/// The message for `event` on the session called `name`.
fn payload(event: &SessionEvent, name: &str) -> PushPayload {
    let (title, body) = match event.kind {
        EventKind::ApprovalRequested => {
            let tool = event.title.as_deref().unwrap_or("a tool");
            (format!("{name} asks to run {tool}"), event.body.clone())
        }
        EventKind::NeedsInput => (format!("{name} needs your input"), event.body.clone()),
        EventKind::Finished => (format!("{name} finished"), event.body.clone()),
        EventKind::Exited => (format!("{name} exited with code {}", event.body.as_deref().unwrap_or("unknown")), None),
        EventKind::Notification | EventKind::Bell => {
            (event.title.clone().unwrap_or_else(|| name.to_owned()), event.body.clone())
        }
    };
    PushPayload {
        title: truncate(&title, MAX_TITLE),
        body: truncate(body.as_deref().unwrap_or_default(), MAX_BODY),
        session: Some(event.session.clone()),
        kind: Some(event.kind),
        // One notification per session: a newer one replaces it.
        tag: format!("session-{}", event.session),
        renotify: matches!(event.kind, EventKind::ApprovalRequested | EventKind::NeedsInput),
        url: format!("/s/{}", event.session),
        at: event.at,
    }
}
