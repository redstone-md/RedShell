//! The public HTTP side: the REST API under `/api`, the WebSocket and the
//! PWA. Every `/api` route needs a sign-in except `/api/auth/info`,
//! sign-in and setup, passkey sign-in, and starting and polling a pairing.

mod account;
mod assets;
mod auth;
mod error;
mod guard;
mod hosts;
mod pairing;
mod passkeys;
mod push;
mod sessions;
mod ws;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn_with_state;
use axum::routing::{delete, get, patch, post, put};

use crate::auth::Auth;
use crate::bus::Bus;
use crate::config::ServerConfig;
use crate::push::Push;
use crate::sessions::Sessions;
use crate::store::Store;
use error::Failure;

pub use assets::CSP;

/// What request handlers share.
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub auth: Auth,
    pub sessions: Arc<Sessions>,
    pub store: Arc<Store>,
    pub bus: Bus,
    pub push: Arc<Push>,
}

pub type Shared = Arc<AppState>;

/// Largest body of a request that needs no sign-in: names, a password, a
/// passkey's answer.
const OPEN_BODY_LIMIT: usize = 16 << 10;
/// Largest body of a signed-in request; a passkey registration with its
/// attestation is the biggest.
const BODY_LIMIT: usize = 64 << 10;

pub fn router(app: Shared) -> Router {
    let open = Router::new()
        .route("/auth/info", get(auth::info))
        .route("/auth/sign-in", post(auth::sign_in))
        .route("/setup", post(auth::setup))
        .route("/auth/passkey/begin", post(passkeys::sign_in_options))
        .route("/auth/passkey/finish", post(passkeys::sign_in))
        .route("/pair", post(pairing::start))
        // A request id (the device polling) or a code (a signed-in browser): see `pairing::show`.
        .route("/pair/{key}", get(pairing::show))
        .layer(DefaultBodyLimit::max(OPEN_BODY_LIMIT));
    let signed_in = Router::new()
        .route("/auth/sign-out", post(auth::sign_out))
        .route("/auth/me", get(auth::me))
        .route("/auth/reauth", post(auth::reauth))
        .route("/auth/reauth/passkey/begin", post(auth::reauth_options))
        .route("/account", get(passkeys::account))
        .route("/account/password", post(account::change_password))
        .route("/account/passkeys", get(passkeys::list))
        .route("/account/passkeys/begin", post(passkeys::registration_options))
        .route("/account/passkeys/finish", post(passkeys::register))
        .route("/account/passkeys/{id}", patch(passkeys::rename).delete(passkeys::revoke))
        .route("/account/passkey-only", put(passkeys::passkey_only))
        .route("/account/devices", get(account::devices))
        .route("/account/devices/{id}", delete(account::revoke_device))
        .route("/account/sessions", get(account::browser_sessions))
        .route("/account/sessions/{id}", delete(account::revoke_browser_session))
        .route("/profiles", get(sessions::profiles))
        .route("/sessions", get(sessions::list).post(sessions::create))
        .route("/sessions/{id}", patch(sessions::rename).delete(sessions::kill))
        .route("/approvals", get(sessions::approvals))
        .route("/approvals/{id}", post(sessions::answer))
        .route("/fs/folders", get(sessions::folders))
        .route("/pair/{code}/approve", post(pairing::approve))
        .route("/pair/{code}/reject", post(pairing::reject))
        .route("/push/key", get(push::key))
        .route(
            "/push/subscriptions",
            get(push::list).post(push::subscribe).put(push::set_events).delete(push::unsubscribe),
        )
        .route("/push/test", post(push::test))
        .route("/hosts", get(hosts::list).post(hosts::create))
        .route("/hosts/{name}", put(hosts::replace).delete(hosts::remove))
        .route("/ws", get(ws::upgrade))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .route_layer(from_fn_with_state(app.clone(), guard::require_auth));
    let api = open
        .merge(signed_in)
        .fallback(|| async { Failure::not_found("API endpoint") })
        .layer(from_fn_with_state(app.clone(), guard::check_origin));
    let mut router = Router::new().nest("/api", api).fallback(assets::serve);
    for layer in assets::security_headers(app.config.https()) {
        router = router.layer(layer);
    }
    router.with_state(app)
}
