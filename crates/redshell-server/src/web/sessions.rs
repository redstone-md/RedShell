//! Sessions, profiles, approvals and folder completion over REST.

use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use redshell_protocol::{
    Approval, ApprovalAnswer, CreateSessionRequest, FolderListing, Profile, RenameSessionRequest, SessionInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Shared;
use super::error::{ApiResult, Failure};
use crate::agents::Answer;
use crate::auth::{Client, Principal};
use crate::sessions::{launch, session_name};
use crate::store::AuditEvent;

/// Most folders one listing returns.
const MAX_FOLDERS: usize = 200;

pub async fn profiles(State(app): State<Shared>) -> ApiResult<Vec<Profile>> {
    let settings = app.sessions.ctx().settings.get();
    Ok(Json(tokio::task::spawn_blocking(move || launch::profiles(&settings)).await.map_err(anyhow::Error::from)?))
}

pub async fn list(State(app): State<Shared>) -> Json<Vec<SessionInfo>> {
    Json(app.sessions.list())
}

pub async fn create(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<CreateSessionRequest>,
) -> ApiResult<SessionInfo> {
    let sessions = app.sessions.clone();
    let info = tokio::task::spawn_blocking(move || sessions.create(req, &principal.user))
        .await
        .map_err(anyhow::Error::from)??;
    Ok(Json(info))
}

pub async fn rename(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(req): Json<RenameSessionRequest>,
) -> ApiResult<SessionInfo> {
    let session = app.sessions.get(&id).ok_or_else(|| Failure::not_found("session"))?;
    session.rename(session_name(req.name).map_err(Failure::bad_request)?);
    Ok(Json(session.info()))
}

pub async fn kill(State(app): State<Shared>, Path(id): Path<String>) -> ApiResult<Value> {
    if app.sessions.kill(&id) { Ok(Json(json!({}))) } else { Err(Failure::not_found("session")) }
}

pub async fn approvals(State(app): State<Shared>) -> Json<Vec<Approval>> {
    Json(app.sessions.ctx().approvals.pending())
}

pub async fn answer(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(id): Path<String>,
    Json(req): Json<ApprovalAnswer>,
) -> ApiResult<Value> {
    answer_approval(&app, &principal, &client, &id, req)?;
    Ok(Json(json!({})))
}

/// Hands an answer to the waiting agent; also used by the WebSocket.
pub fn answer_approval(
    app: &Shared,
    principal: &Principal,
    client: &Client,
    id: &str,
    req: ApprovalAnswer,
) -> Result<(), Failure> {
    let answer = Answer { decision: req.decision, message: req.message };
    let approval = app
        .sessions
        .ctx()
        .approvals
        .answer(id, answer, &principal.label)
        .ok_or_else(|| Failure::not_found("approval"))?;
    let detail = format!("{:?} {}: {}", req.decision, approval.tool, approval.summary);
    let user = &principal.user;
    app.store.audit(AuditEvent::ApprovalAnswered, Some(user.id), Some(&user.username), Some(&client.ip), &detail);
    Ok(())
}

#[derive(Deserialize)]
pub struct FolderQuery {
    path: String,
}

/// Subfolders of an absolute folder, as the server's user sees them.
pub async fn folders(Query(query): Query<FolderQuery>) -> ApiResult<FolderListing> {
    let path = launch::folder(&query.path).map_err(Failure::bad_request)?;
    let listing = tokio::task::spawn_blocking(move || -> Result<FolderListing, String> {
        let entries = std::fs::read_dir(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let mut folders: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        folders.sort_by_key(|name| name.to_lowercase());
        let truncated = folders.len() > MAX_FOLDERS;
        folders.truncate(MAX_FOLDERS);
        Ok(FolderListing { path: query.path, folders, truncated })
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(Failure::forbidden)?;
    Ok(Json(listing))
}
