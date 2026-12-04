//! The server's terminal sessions: created from profiles, kept until they
//! are killed, whoever is connected.

pub mod launch;
mod output;
mod session;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use redshell_protocol::{CreateSessionRequest, EventKind, SessionInfo, SessionKind, User};

pub use output::Feed;
pub use session::{AgentHook, Session, session_name};

use crate::agents::{self, Approvals};
use crate::bus::{Bus, BusEvent};
use crate::config::LiveSettings;
use crate::now_ms;
use crate::store::Store;

/// What sessions share with the rest of the server.
pub struct Ctx {
    /// `config.toml`, which the hosts API edits while sessions run.
    pub settings: LiveSettings,
    pub config_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub bus: Bus,
    pub store: Arc<Store>,
    pub approvals: Approvals,
    pub runtime: tokio::runtime::Handle,
    /// The loopback listener agent hooks post to.
    pub hook_addr: SocketAddr,
    pub approval_timeout: Duration,
}

impl Ctx {
    /// Raises an event on `session` for every subscribed client.
    pub fn event(&self, session: &str, kind: EventKind, title: Option<String>, body: Option<String>) {
        let event = redshell_protocol::SessionEvent { session: session.to_owned(), kind, title, body, at: now_ms() };
        self.bus.send(BusEvent::Event(event));
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("{0}")]
    BadRequest(String),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

pub struct Sessions {
    ctx: Arc<Ctx>,
    map: RwLock<HashMap<String, Arc<Session>>>,
}

impl Sessions {
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self { ctx, map: RwLock::new(HashMap::new()) }
    }

    pub fn ctx(&self) -> &Arc<Ctx> {
        &self.ctx
    }

    pub fn create(&self, req: CreateSessionRequest, user: &User) -> Result<SessionInfo, CreateError> {
        let name = session_name(req.name.clone()).map_err(CreateError::BadRequest)?;
        let mut launch =
            launch::resolve(&req, &self.ctx.settings.get(), &self.ctx.config_dir).map_err(CreateError::BadRequest)?;
        let id = uuid::Uuid::new_v4().to_string();
        let hook = agents::prepare(&mut launch, &id, &self.ctx)?;
        let size = (req.cols.unwrap_or(100), req.rows.unwrap_or(30));
        let command = launch.spec.display();
        let session = match Session::spawn(id.clone(), launch, hook, size, self.ctx.clone()) {
            Ok(session) => session,
            Err(err) => return Err(CreateError::BadRequest(format!("{err:#}"))),
        };
        if name.is_some() {
            session.rename(name);
        }
        let launch = &session.launch;
        let kind = match launch.kind {
            SessionKind::Shell => "shell",
            SessionKind::Agent => "agent",
            SessionKind::Ssh => "ssh",
            SessionKind::Command => "command",
        };
        let row = crate::store::SessionRow {
            id: &id,
            kind,
            profile: launch.profile.as_deref(),
            command: &command,
            cwd: launch.start_cwd.as_deref(),
            created_by: user.id,
            created_at: session.created_at,
        };
        if let Err(err) = self.ctx.store.record_session(&row) {
            log::error!("recording session {id}: {err:#}");
        }
        // The command line stays in the session record: arguments can carry secrets.
        log::info!("{} started {kind} session {id}", user.username);
        let info = session.info();
        self.map.write().insert(id.clone(), session);
        self.ctx.bus.send(BusEvent::SessionChanged(id));
        Ok(info)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.map.read().get(id).cloned()
    }

    /// Every session, oldest first.
    pub fn list(&self) -> Vec<SessionInfo> {
        let sessions: Vec<Arc<Session>> = self.map.read().values().cloned().collect();
        let mut list: Vec<SessionInfo> = sessions.iter().map(|s| s.info()).collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// Ends a session and forgets it; `false` when there is none.
    pub fn kill(&self, id: &str) -> bool {
        let Some(session) = self.map.write().remove(id) else { return false };
        session.kill();
        if !session.is_exited()
            && let Err(err) = self.ctx.store.record_session_end(id, None)
        {
            log::error!("recording the end of session {id}: {err:#}");
        }
        self.ctx.bus.send(BusEvent::SessionRemoved(id.to_owned()));
        true
    }

    /// Kills everything (the server is stopping).
    pub fn shutdown(&self) {
        let ids: Vec<String> = self.map.read().keys().cloned().collect();
        for id in ids {
            self.kill(&id);
        }
    }
}
