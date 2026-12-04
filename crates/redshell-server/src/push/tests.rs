//! Push against a local fake push service: the message arrives encrypted
//! for the browser's keys (RFC 8291) and signed (VAPID), and a
//! subscription the service no longer knows is dropped.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use redshell_protocol::{PushSubscriptionKeys, SessionEvent};
use tokio::sync::mpsc;
use web_push_native::p256::SecretKey;
use web_push_native::p256::elliptic_curve::sec1::ToEncodedPoint as _;

use super::*;
use crate::store::Credential;

/// What the fake push service received.
type Received = (HeaderMap, Bytes);

/// A push service on loopback: `/ok` takes messages, `/gone` answers 410.
async fn push_service() -> (String, mpsc::UnboundedReceiver<Received>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = Router::new()
        .route(
            "/ok",
            post(|State(tx): State<mpsc::UnboundedSender<Received>>, headers: HeaderMap, body: Bytes| async move {
                let _ = tx.send((headers, body));
                StatusCode::CREATED
            }),
        )
        .route("/gone", post(|| async { StatusCode::GONE }))
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, rx)
}

/// A browser's subscription keys.
struct BrowserKeys {
    secret: SecretKey,
    auth: [u8; AUTH_LEN],
}

impl BrowserKeys {
    fn new() -> Self {
        Self { secret: SecretKey::random(&mut rand_core::OsRng), auth: *b"0123456789abcdef" }
    }

    fn public(&self) -> Vec<u8> {
        self.secret.public_key().to_encoded_point(false).as_bytes().to_vec()
    }
}

fn push(store: Arc<Store>) -> Push {
    let sender = Sender::unchecked(ES256KeyPair::generate(), "mailto:test@example.com".into());
    Push { sender, store, notified: Mutex::default() }
}

fn subscribed(store: &Store, endpoint: &str, keys: &BrowserKeys) -> PushSubscription {
    let user = store.create_user("u", "h").unwrap().unwrap();
    let Credential::Browser(browser) =
        store.create_browser_session(user.id, b"t", now_ms() + 60_000, "ip", None, "Browser").unwrap()
    else {
        unreachable!()
    };
    store.set_push_subscription(user.id, browser, endpoint, (&keys.public(), &keys.auth), &PushEvent::ALL).unwrap();
    store.push_subscription(user.id, endpoint).unwrap().unwrap()
}

#[tokio::test]
async fn messages_arrive_encrypted_for_the_browser_and_signed() {
    let (base, mut received) = push_service().await;
    let store = Arc::new(Store::in_memory());
    let keys = BrowserKeys::new();
    let push = push(store.clone());
    let subscription = subscribed(&store, &format!("{base}/ok"), &keys);
    assert_eq!(push.test(subscription).await, Delivery::Sent);

    let (headers, body) = received.recv().await.unwrap();
    assert_eq!(headers["content-encoding"], "aes128gcm");
    assert_eq!(headers["urgency"], "high");
    assert!(headers.contains_key("ttl"));
    let vapid = headers["authorization"].to_str().unwrap();
    assert!(vapid.starts_with("vapid t=") && vapid.ends_with(&format!("k={}", push.public_key())), "{vapid}");
    let auth = web_push_native::Auth::clone_from_slice(&keys.auth);
    let plain = web_push_native::decrypt(body.to_vec(), &keys.secret, &auth).unwrap();
    let payload: PushPayload = serde_json::from_slice(&plain).unwrap();
    assert_eq!((payload.title.as_str(), payload.url.as_str()), ("RedShell", "/"));
}

#[test]
fn the_vapid_key_is_kept_across_starts() {
    let store = Arc::new(Store::in_memory());
    let first = Push::new(store.clone(), Some("https://box.example")).unwrap().public_key();
    assert_eq!(Push::new(store, None).unwrap().public_key(), first);
}

#[tokio::test]
async fn a_subscription_its_service_forgot_is_dropped() {
    let (base, _received) = push_service().await;
    let store = Arc::new(Store::in_memory());
    let subscription = subscribed(&store, &format!("{base}/gone"), &BrowserKeys::new());
    assert_eq!(push(store.clone()).test(subscription).await, Delivery::Gone);
    assert!(store.push_subscriptions().unwrap().is_empty());
}

#[test]
fn program_notifications_are_pushed_at_most_every_few_seconds() {
    let push = push(Arc::new(Store::in_memory()));
    assert!(push.notification_due("s1"));
    assert!(!push.notification_due("s1"), "a program printing OSC 9 in a loop");
    assert!(push.notification_due("s2"), "other sessions are their own");
}

#[test]
fn subscriptions_are_checked() {
    let keys = BrowserKeys::new();
    let request = |endpoint: &str, auth: &[u8]| PushSubscribeRequest {
        endpoint: endpoint.into(),
        keys: PushSubscriptionKeys {
            p256dh: URL_SAFE_NO_PAD.encode(keys.public()),
            auth: URL_SAFE_NO_PAD.encode(auth),
        },
        events: None,
    };
    let checked = check_subscription(&request("https://fcm.googleapis.com/fcm/send/x", &keys.auth)).unwrap();
    assert_eq!((checked.p256dh, checked.auth), (keys.public(), keys.auth.to_vec()));
    assert!(check_subscription(&request("https://fcm.googleapis.com/x", b"short")).is_err());
    assert!(check_subscription(&request("http://fcm.googleapis.com/x", &keys.auth)).is_err());
    assert!(check_subscription(&request("https://169.254.169.254/x", &keys.auth)).is_err());
    let mut bad_key = request("https://fcm.googleapis.com/x", &keys.auth);
    bad_key.keys.p256dh = URL_SAFE_NO_PAD.encode([4u8; 65]);
    assert!(check_subscription(&bad_key).is_err());
}

#[test]
fn events_become_short_messages_for_those_who_want_them() {
    let event = |kind, title: Option<&str>, body: Option<&str>| SessionEvent {
        session: "s1".into(),
        kind,
        title: title.map(Into::into),
        body: body.map(Into::into),
        at: 5,
    };
    let approval = event(EventKind::ApprovalRequested, Some("Bash"), Some("rm -rf build"));
    assert_eq!(push_event(&approval), Some(PushEvent::ApprovalRequested));
    let message = payload(&approval, "api");
    assert_eq!((message.title.as_str(), message.body.as_str()), ("api asks to run Bash", "rm -rf build"));
    assert_eq!((message.url.as_str(), message.renotify, message.session.as_deref()), ("/s/s1", true, Some("s1")));

    assert_eq!(push_event(&event(EventKind::Exited, None, Some("0"))), None, "a clean exit");
    assert_eq!(push_event(&event(EventKind::Exited, None, Some("2"))), Some(PushEvent::Failed));
    assert_eq!(push_event(&event(EventKind::Bell, None, None)), None);
    let long = "x".repeat(5000);
    let finished = payload(&event(EventKind::Finished, None, Some(&long)), "api");
    assert_eq!((finished.body.chars().count(), finished.renotify), (MAX_BODY + 1, false));

    let subscription = PushSubscription {
        id: 1,
        user_id: 7,
        endpoint: String::new(),
        p256dh: Vec::new(),
        auth: Vec::new(),
        events: vec![PushEvent::Finished],
    };
    assert!(sends(&subscription, PushEvent::Finished, |_| false));
    assert!(!sends(&subscription, PushEvent::Finished, |user| user == 7), "typing into the session");
    assert!(!sends(&subscription, PushEvent::NeedsInput, |_| false), "not asked for");
}
