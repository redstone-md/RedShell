//! `/api/account/*`: the password and where the user is signed in.

use axum::extract::{Path, State};
use axum::{Extension, Json};
use redshell_protocol::{BrowserSession, ChangePasswordRequest, Device};
use serde_json::{Value, json};

use super::Shared;
use super::error::{ApiResult, Failure};
use crate::auth::{Client, Principal};
use crate::store::Credential;

pub async fn change_password(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<Value> {
    app.auth.change_password(&principal, req, &client).await?;
    Ok(Json(json!({})))
}

pub async fn devices(State(app): State<Shared>, Extension(principal): Extension<Principal>) -> ApiResult<Vec<Device>> {
    let mut devices = app.store.devices(principal.user.id)?;
    for device in &mut devices {
        device.current = principal.credential == Credential::Device(device.id);
    }
    Ok(Json(devices))
}

pub async fn browser_sessions(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
) -> ApiResult<Vec<BrowserSession>> {
    let mut sessions = app.store.browser_sessions(principal.user.id)?;
    for session in &mut sessions {
        session.current = principal.credential == Credential::Browser(session.id);
    }
    Ok(Json(sessions))
}

pub async fn revoke_device(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(id): Path<i64>,
) -> ApiResult<Value> {
    revoke(&app, &principal, &client, Credential::Device(id), "device")
}

pub async fn revoke_browser_session(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(id): Path<i64>,
) -> ApiResult<Value> {
    revoke(&app, &principal, &client, Credential::Browser(id), "browser session")
}

fn revoke(
    app: &Shared,
    principal: &Principal,
    client: &Client,
    credential: Credential,
    what: &str,
) -> ApiResult<Value> {
    if app.auth.revoke(principal, credential, client)? { Ok(Json(json!({}))) } else { Err(Failure::not_found(what)) }
}
