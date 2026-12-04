//! Passkeys over REST: signing in with one (open), and registering,
//! listing, renaming and revoking them, the account and passkey-only mode
//! (signed in).

use axum::extract::{Path, State};
use axum::response::Response;
use axum::{Extension, Json};
use redshell_protocol::{
    Account, Passkey, PasskeyChallenge, PasskeyOnlyRequest, PasskeySignInRequest, RegisterPasskeyRequest,
    RenamePasskeyRequest,
};
use serde_json::{Value, json};

use super::Shared;
use super::auth::signed_in;
use super::error::{ApiResult, Failure};
use crate::auth::{Client, Principal};

pub async fn sign_in_options(State(app): State<Shared>) -> ApiResult<PasskeyChallenge> {
    Ok(Json(app.auth.start_passkey_sign_in()?))
}

pub async fn sign_in(
    State(app): State<Shared>,
    client: Client,
    Json(req): Json<PasskeySignInRequest>,
) -> Result<Response, Failure> {
    Ok(signed_in(app.auth.passkey_sign_in(req, &client)?))
}

pub async fn registration_options(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<PasskeyChallenge> {
    Ok(Json(app.auth.start_passkey_registration(&principal)?))
}

pub async fn register(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Json(req): Json<RegisterPasskeyRequest>,
) -> ApiResult<Passkey> {
    Ok(Json(app.auth.register_passkey(&principal, req, &client)?))
}

pub async fn list(State(app): State<Shared>, Extension(principal): Extension<Principal>) -> ApiResult<Vec<Passkey>> {
    Ok(Json(app.store.passkeys(principal.user.id)?))
}

pub async fn rename(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<i64>,
    Json(req): Json<RenamePasskeyRequest>,
) -> ApiResult<Passkey> {
    Ok(Json(app.auth.rename_passkey(&principal, id, &req.name)?))
}

pub async fn revoke(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(id): Path<i64>,
) -> ApiResult<Value> {
    app.auth.revoke_passkey(&principal, id, &client)?;
    Ok(Json(json!({})))
}

pub async fn passkey_only(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Json(req): Json<PasskeyOnlyRequest>,
) -> ApiResult<Account> {
    app.auth.set_passkey_only(&principal, req.enabled, &client)?;
    account(State(app), Extension(principal)).await
}

/// `GET /api/account`: the user and how they sign in.
pub async fn account(State(app): State<Shared>, Extension(principal): Extension<Principal>) -> ApiResult<Account> {
    let user = &principal.user;
    let record = app.store.user_by_id(user.id)?.ok_or_else(Failure::unauthorized)?;
    Ok(Json(Account {
        id: user.id,
        username: user.username.clone(),
        created_at: user.created_at,
        passkey_only: record.passkey_only,
        passkeys: app.store.passkeys(user.id)?.len() as u32,
        passkeys_available: app.auth.passkeys_available(),
        reauth_expires_at: principal.reauth_expires_at(),
    }))
}
