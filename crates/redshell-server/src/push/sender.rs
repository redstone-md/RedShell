//! Sends one Web Push message: RFC 8291 encryption and a VAPID signature
//! (`web-push-native`), posted with `reqwest` over rustls. Redirects and
//! proxies are off, and names resolve to public addresses only.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike as _, ES256KeyPair};
use web_push_native::p256::PublicKey;
use web_push_native::{Auth, WebPushBuilder};

use super::target::{PublicResolver, check_endpoint};
use crate::store::PushSubscription;

/// How long a push service keeps a message for an offline device; also the
/// lifetime of the VAPID signature (at most 24 hours).
const MESSAGE_TTL: Duration = Duration::from_secs(60 * 60);
/// A push service that has not answered by then is skipped.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Bytes of a subscription's auth secret.
pub const AUTH_LEN: usize = 16;

/// What became of a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// The subscription is gone for good (404, 410): forget it.
    Gone,
    Failed(String),
}

pub struct Sender {
    http: reqwest::Client,
    vapid: ES256KeyPair,
    /// VAPID `sub`: who runs this server, for the push service.
    contact: String,
    /// Off only in tests, which post to a local fake push service.
    check_targets: bool,
}

impl Sender {
    pub fn new(vapid: ES256KeyPair, contact: String) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .dns_resolver(std::sync::Arc::new(PublicResolver))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("redshell-server/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, vapid, contact, check_targets: true })
    }

    /// Posts anywhere, for tests against a local push service.
    #[cfg(test)]
    pub fn unchecked(vapid: ES256KeyPair, contact: String) -> Self {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        Self { http, vapid, contact, check_targets: false }
    }

    /// The VAPID public key (uncompressed point, base64url): the
    /// `applicationServerKey` browsers subscribe with.
    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.vapid.public_key().public_key().to_bytes_uncompressed())
    }

    /// Encrypts `payload` for `subscription` and posts it.
    pub async fn send(&self, subscription: &PushSubscription, payload: &[u8], urgent: bool) -> Delivery {
        match self.request(subscription, payload, urgent) {
            Ok(request) => match self.http.execute(request).await {
                Ok(response) => match response.status().as_u16() {
                    200..=299 => Delivery::Sent,
                    404 | 410 => Delivery::Gone,
                    status => Delivery::Failed(format!("the push service answered {status}")),
                },
                // The endpoint is the browser's capability: keep it out of messages and logs.
                Err(err) => Delivery::Failed(format!("{}", err.without_url())),
            },
            Err(err) => Delivery::Failed(format!("{err:#}")),
        }
    }

    fn request(
        &self,
        subscription: &PushSubscription,
        payload: &[u8],
        urgent: bool,
    ) -> anyhow::Result<reqwest::Request> {
        if self.check_targets {
            check_endpoint(&subscription.endpoint).map_err(anyhow::Error::msg)?;
        }
        let ua_public = PublicKey::from_sec1_bytes(&subscription.p256dh)?;
        // `clone_from_slice` panics on any other length.
        anyhow::ensure!(subscription.auth.len() == AUTH_LEN, "the subscription's auth secret is malformed");
        let ua_auth = Auth::clone_from_slice(&subscription.auth);
        let request = WebPushBuilder::new(subscription.endpoint.parse()?, ua_public, ua_auth)
            .with_valid_duration(MESSAGE_TTL)
            .with_vapid(&self.vapid, &self.contact)
            .build(payload)?;
        let mut request = reqwest::Request::try_from(request)?;
        let urgency = if urgent { "high" } else { "normal" };
        request.headers_mut().insert("urgency", reqwest::header::HeaderValue::from_static(urgency));
        Ok(request)
    }
}
