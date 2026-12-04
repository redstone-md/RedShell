//! `/api/pair*`: desktop pairing (see `auth::pairing`). Starting a request
//! and polling it are open; looking up, approving and rejecting a code
//! need a sign-in. A code is only taken from the path the app builds from
//! what the user typed: a request carrying a query is refused, so no link
//! can stand in for typing.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use redshell_protocol::{PairRequest, PairStarted, PairingInfo};

use super::Shared;
use super::error::{ApiResult, Failure};
use super::guard::{bearer, principal};
use crate::auth::{Client, Principal, is_pairing_code};

pub async fn start(State(app): State<Shared>, client: Client, Json(req): Json<PairRequest>) -> ApiResult<PairStarted> {
    Ok(Json(app.auth.start_pairing(&req.device_name, req.platform.as_deref(), &client)?))
}

/// `GET /api/pair/{key}`: with a code, the request it names, for a
/// signed-in user (`PairingInfo`); with a request id, its state for the
/// device polling with `Authorization: Bearer <poll secret>` (`PairStatus`).
/// Ids and codes never look alike.
pub async fn show(
    State(app): State<Shared>,
    client: Client,
    Path(key): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    if is_pairing_code(&key) {
        let principal = principal(&app, &headers, &client).ok_or_else(Failure::unauthorized)?;
        return Ok(answer(&app, &principal, &client, &key, query, None)?.into_response());
    }
    let secret = bearer(&headers).unwrap_or_default();
    Ok(Json(app.auth.poll_pairing(&key, &secret, &client)?).into_response())
}

pub async fn approve(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(code): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<PairingInfo> {
    answer(&app, &principal, &client, &code, query, Some(true))
}

pub async fn reject(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(code): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<PairingInfo> {
    answer(&app, &principal, &client, &code, query, Some(false))
}

fn answer(
    app: &Shared,
    principal: &Principal,
    client: &Client,
    code: &str,
    query: Option<String>,
    approve: Option<bool>,
) -> ApiResult<PairingInfo> {
    if query.is_some_and(|q| !q.is_empty()) {
        return Err(Failure::bad_request("type the code the device shows; links are not accepted"));
    }
    Ok(Json(app.auth.pairing_by_code(principal, code, approve, client)?))
}
