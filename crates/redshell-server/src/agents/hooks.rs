//! The loopback listener agent hooks post to.
//!
//! Routes: `POST /claude/{session}/{token}` and `POST /codex/{session}/{token}`.
//! An unknown session and a wrong token get the same 404, before the body
//! is read; a body is at most [`MAX_BODY`].

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use redshell_protocol::{AgentState, ApprovalOutcome, EventKind};

use super::claude::{self, Effect, HookInput};
use super::codex::Notify;
use crate::now_ms;
use crate::sessions::{Ctx, Session, Sessions};

/// Who settles an approval the agent moved on from.
const IN_TERMINAL: &str = "terminal";
/// Largest hook body. PostToolUse carries the tool's whole response; a
/// bigger one is refused, and the approval it would settle is settled by
/// the agent's next prompt or stop instead.
const MAX_BODY: usize = 1 << 20;

pub fn router(sessions: Arc<Sessions>) -> Router {
    Router::new()
        .route("/claude/{session}/{token}", post(claude_hook))
        .route("/codex/{session}/{token}", post(codex_hook))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(sessions)
}

/// The session a hook URL names, with its token checked. Extracted from the
/// path alone, ahead of the body, so a wrong token never gets its body read.
struct HookSession(Arc<Session>);

impl FromRequestParts<Arc<Sessions>> for HookSession {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, sessions: &Arc<Sessions>) -> Result<Self, Self::Rejection> {
        let Path((id, token)) =
            Path::<(String, String)>::from_request_parts(parts, sessions).await.map_err(|_| StatusCode::NOT_FOUND)?;
        let session = sessions.get(&id).filter(|s| s.hook_token_matches(&token)).ok_or(StatusCode::NOT_FOUND)?;
        Ok(Self(session))
    }
}

async fn claude_hook(
    State(sessions): State<Arc<Sessions>>,
    HookSession(session): HookSession,
    Json(input): Json<HookInput>,
) -> Response {
    let id = session.id.clone();
    let ctx = sessions.ctx().clone();
    // Requests answered in Claude's own dialog stay open on our side: the agent moving on settles them.
    match input.effect() {
        Effect::Ask => return ask(&ctx, &session, &input).await,
        Effect::ToolDone { tool, input } => {
            ctx.approvals.settle_call(&id, &tool, &input, IN_TERMINAL);
            working(&ctx, &session);
        }
        Effect::PromptSubmitted => {
            ctx.approvals.settle_session(&id, ApprovalOutcome::Terminal, Some(IN_TERMINAL));
            working(&ctx, &session);
        }
        Effect::Finished(message) => {
            ctx.approvals.settle_session(&id, ApprovalOutcome::Terminal, Some(IN_TERMINAL));
            finished(&ctx, &session, message);
        }
        Effect::NeedsInput(message) => {
            session.update_agent(|_, _| Some((AgentState::NeedsInput, None)));
            ctx.event(&id, EventKind::NeedsInput, None, message);
        }
        Effect::Notify { title, body } => ctx.event(&id, EventKind::Notification, title, body),
        Effect::Nothing => {}
    }
    StatusCode::OK.into_response()
}

/// Holds a PermissionRequest until it is answered, settled or times out.
async fn ask(ctx: &Arc<Ctx>, session: &Session, input: &HookInput) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let approval = input.approval(id.clone(), session.id.clone(), now_ms(), ctx.approval_timeout);
    session.update_agent(|_, _| Some((AgentState::NeedsApproval, None)));
    ctx.event(&session.id, EventKind::ApprovalRequested, Some(approval.tool.clone()), Some(approval.summary.clone()));
    let reply = ctx.approvals.open(approval.clone());
    session.changed();
    // Claude may hang up first (it was answered and closed): settle then.
    let _guard = SettleOnDrop { ctx: ctx.clone(), id: id.clone() };
    let answer = match tokio::time::timeout(ctx.approval_timeout, reply).await {
        Ok(answer) => answer.ok(),
        Err(_) => {
            ctx.approvals.settle(&id, ApprovalOutcome::TimedOut);
            None
        }
    };
    let reply = claude::decision(answer.as_ref(), &approval);
    // Without a decision Claude's own dialog is still up: the session keeps waiting.
    if reply.is_some() {
        working(ctx, session);
    }
    session.changed();
    match reply {
        Some(body) => Json(body).into_response(),
        None => StatusCode::OK.into_response(),
    }
}

/// The agent is back at work, unless another approval still waits.
fn working(ctx: &Ctx, session: &Session) {
    let state = if ctx.approvals.count(&session.id) > 0 { AgentState::NeedsApproval } else { AgentState::Working };
    session.update_agent(|_, _| Some((state, None)));
}

struct SettleOnDrop {
    ctx: Arc<Ctx>,
    id: String,
}

impl Drop for SettleOnDrop {
    fn drop(&mut self) {
        self.ctx.approvals.settle(&self.id, ApprovalOutcome::Terminal);
    }
}

fn finished(ctx: &Ctx, session: &Session, message: Option<String>) {
    session.update_agent(|_, _| Some((AgentState::Finished, message.clone())));
    ctx.event(&session.id, EventKind::Finished, None, message);
}

async fn codex_hook(
    State(sessions): State<Arc<Sessions>>,
    HookSession(session): HookSession,
    Json(notify): Json<Notify>,
) -> StatusCode {
    if notify.turn_complete() {
        finished(sessions.ctx(), &session, notify.last_assistant_message);
    }
    StatusCode::OK
}
