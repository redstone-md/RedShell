//! `/api/hosts`: the server's SSH hosts. Saved hosts are the
//! `[[ssh.hosts]]` entries of its `config.toml`, edited in place with the
//! file's comments kept; hosts only in `~/.ssh/config` are listed too. New
//! sessions and the profile list use a change at once.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use redshell_protocol::SshHost;
use serde_json::{Value, json};

use super::Shared;
use super::error::{ApiResult, Failure};
use crate::auth::{Client, Principal};
use crate::hosts::{self, HostBook, HostError};
use crate::store::AuditEvent;

pub async fn list(State(app): State<Shared>) -> ApiResult<Vec<SshHost>> {
    let ctx = app.sessions.ctx().clone();
    let list = tokio::task::spawn_blocking(move || HostBook::load(&mut ctx.settings.get().ssh).list());
    Ok(Json(list.await.map_err(anyhow::Error::from)?))
}

/// Saves a new host; a host the desktop sends to the server arrives here.
pub async fn create(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Json(host): Json<SshHost>,
) -> Result<(StatusCode, Json<SshHost>), Failure> {
    let saved = edit(&app, move |book| book.save(None, hosts::from_wire(host))).await?;
    audit(&app, &principal, &client, AuditEvent::HostSaved, &saved_detail(&saved));
    Ok((StatusCode::CREATED, Json(saved)))
}

/// Saves over the host `name` (possibly renaming it), or over a host of
/// `~/.ssh/config` under its own name.
pub async fn replace(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(name): Path<String>,
    Json(host): Json<SshHost>,
) -> ApiResult<SshHost> {
    let saved = edit(&app, move |book| book.save(Some(&name), hosts::from_wire(host))).await?;
    audit(&app, &principal, &client, AuditEvent::HostSaved, &saved_detail(&saved));
    Ok(Json(saved))
}

pub async fn remove(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
    Path(name): Path<String>,
) -> ApiResult<Value> {
    let removed = name.clone();
    edit(&app, move |book| book.remove(&removed)).await?;
    audit(&app, &principal, &client, AuditEvent::HostRemoved, &name);
    Ok(Json(json!({})))
}

/// Runs `change` on the saved hosts as `config.toml` has them now, off the
/// async workers: it reads and writes files.
async fn edit<R: Send + 'static>(
    app: &Shared,
    change: impl FnOnce(&mut HostBook) -> Result<R, HostError> + Send + 'static,
) -> Result<R, Failure> {
    let ctx = app.sessions.ctx().clone();
    let edited = tokio::task::spawn_blocking(move || ctx.settings.edit(|s| change(&mut HostBook::load(&mut s.ssh))));
    Ok(edited.await.map_err(anyhow::Error::from)??)
}

/// A saved host for the audit log: its name, and the fields that run
/// commands on connect (extra ssh arguments, the startup command) in full.
fn saved_detail(host: &SshHost) -> String {
    let mut detail = host.name.clone();
    if !host.extra_args.is_empty() {
        detail.push_str(&format!("; extra_args: {:?}", host.extra_args));
    }
    if let Some(command) = &host.startup_command {
        detail.push_str(&format!("; startup_command: {command:?}"));
    }
    detail
}

fn audit(app: &Shared, principal: &Principal, client: &Client, event: AuditEvent, host: &str) {
    let user = &principal.user;
    app.store.audit(event, Some(user.id), Some(&user.username), Some(&client.ip), host);
}
