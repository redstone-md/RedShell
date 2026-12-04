//! `/api/push/*`: the VAPID key, the user's subscriptions and what each is
//! sent, and a test message. A browser session subscribes itself; the
//! others are named by their endpoint and must be the user's own.

use axum::extract::State;
use axum::{Extension, Json};
use redshell_protocol::{
    ErrorCode, PushEndpoint, PushEvent, PushEventsRequest, PushKey, PushSubscribeRequest, PushSubscriptionInfo,
};
use serde_json::{Value, json};

use super::Shared;
use super::error::{ApiResult, Failure};
use crate::auth::Principal;
use crate::push::{self, Delivery};
use crate::store::Credential;

pub async fn key(State(app): State<Shared>) -> Json<PushKey> {
    Json(PushKey { vapid_public_key: app.push.public_key() })
}

pub async fn list(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Vec<PushSubscriptionInfo>> {
    let browser = match principal.credential {
        Credential::Browser(id) => Some(id),
        Credential::Device(_) => None,
    };
    Ok(Json(app.store.user_push_subscriptions(principal.user.id, browser)?))
}

/// Subscribes this browser session, replacing its earlier subscription.
pub async fn subscribe(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<PushSubscribeRequest>,
) -> ApiResult<Value> {
    let Credential::Browser(browser) = principal.credential else {
        return Err(Failure::bad_request("push notifications are for browsers"));
    };
    let keys = push::check_subscription(&req).map_err(Failure::bad_request)?;
    let events = req.events.unwrap_or_else(|| PushEvent::ALL.to_vec());
    let (user, keys) = (principal.user.id, (keys.p256dh.as_slice(), keys.auth.as_slice()));
    if app.store.set_push_subscription(user, browser, &req.endpoint, keys, &events)? {
        Ok(Json(json!({})))
    } else {
        Err(Failure::new(ErrorCode::Conflict, "another account receives pushes at this endpoint"))
    }
}

pub async fn set_events(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<PushEventsRequest>,
) -> ApiResult<Value> {
    found(app.store.set_push_events(principal.user.id, &req.endpoint, &req.events)?)
}

pub async fn unsubscribe(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<PushEndpoint>,
) -> ApiResult<Value> {
    found(app.store.remove_push_subscription(principal.user.id, &req.endpoint)?)
}

/// Sends a test message to one of the user's subscriptions and says
/// whether the push service took it. Why it did not goes to the log only:
/// the answer of a host the browser named is not repeated to the client.
pub async fn test(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<PushEndpoint>,
) -> ApiResult<Value> {
    let subscription = app.store.push_subscription(principal.user.id, &req.endpoint)?;
    match app.push.test(subscription.ok_or_else(|| Failure::not_found("push subscription"))?).await {
        Delivery::Sent => Ok(Json(json!({}))),
        // A subscription the push service no longer knows is dropped; the answer is the same.
        failed => {
            if let Delivery::Failed(why) = failed {
                log::info!("a test push was not delivered: {why}");
            }
            Err(Failure::new(ErrorCode::Unavailable, "the push service did not take the test message"))
        }
    }
}

fn found(changed: bool) -> ApiResult<Value> {
    if changed { Ok(Json(json!({}))) } else { Err(Failure::not_found("push subscription")) }
}
