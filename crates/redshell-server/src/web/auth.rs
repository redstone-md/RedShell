//! `/api/auth/*` and `/api/setup`: open to everyone (sign-out and `me`
//! need a sign-in).

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use redshell_protocol::{
    PROTOCOL_VERSION, PasskeyChallenge, ReauthRequest, ReauthResponse, ServerInfo, SetupRequest, SignInRequest,
    SignInResponse, User,
};

use super::Shared;
use super::error::{ApiResult, Failure};
use super::guard::{clear_cookie, set_cookie};
use crate::auth::{Client, Issued, Principal, SignedIn, password};

pub async fn info(State(app): State<Shared>) -> ApiResult<ServerInfo> {
    let setup_required = app.auth.announce_setup()?.is_some();
    Ok(Json(ServerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: PROTOCOL_VERSION,
        setup_required,
        min_password_length: password::MIN_LENGTH as u32,
        passkeys: app.auth.passkeys_available(),
    }))
}

pub async fn setup(
    State(app): State<Shared>,
    client: Client,
    Json(req): Json<SetupRequest>,
) -> Result<Response, Failure> {
    Ok(signed_in(app.auth.setup(req, &client).await?))
}

pub async fn sign_in(
    State(app): State<Shared>,
    client: Client,
    Json(req): Json<SignInRequest>,
) -> Result<Response, Failure> {
    Ok(signed_in(app.auth.sign_in(req, &client).await?))
}

/// The response for a new sign-in: a cookie for a browser, the token in
/// the body for a device.
pub fn signed_in(done: SignedIn) -> Response {
    match done.issued {
        Issued::Cookie(token) => {
            ([(header::SET_COOKIE, set_cookie(&token))], Json(SignInResponse { user: done.user, device_token: None }))
                .into_response()
        }
        Issued::DeviceToken(token) => {
            Json(SignInResponse { user: done.user, device_token: Some(token) }).into_response()
        }
    }
}

pub async fn sign_out(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
) -> Result<Response, Failure> {
    app.auth.sign_out(&principal, &client)?;
    Ok(([(header::SET_COOKIE, clear_cookie())], Json(serde_json::json!({}))).into_response())
}

/// `POST /api/auth/reauth`: the password or a passkey again, for changes
/// that need a recent re-authentication.
pub async fn reauth(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Json(req): Json<ReauthRequest>,
) -> ApiResult<ReauthResponse> {
    Ok(Json(app.auth.reauth(&principal, req, &client).await?))
}

/// `POST /api/auth/reauth/passkey/begin`: a challenge for one of the
/// user's passkeys.
pub async fn reauth_options(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<PasskeyChallenge> {
    Ok(Json(app.auth.start_passkey_reauth(&principal)?))
}

pub async fn me(Extension(principal): Extension<Principal>) -> Json<User> {
    Json(principal.user)
}
