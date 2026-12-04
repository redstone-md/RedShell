//! # redshell-server
//!
//! Headless RedShell: terminal sessions (shells, coding agents, SSH hosts)
//! owned by the server, which any number of clients attach to: the desktop
//! and the RedShell Remote PWA it serves. Sessions outlive every client.
//!
//! * [`config`] – the config directory and the `[server]` section.
//! * `store` – SQLite: accounts, credentials, audit log, session metadata.
//! * `auth` – setup, password sign-in with backoff, cookies and device tokens.
//! * `sessions` – PTY sessions, their output fan-out and snapshots.
//! * `agents` – Claude Code and Codex hooks on a loopback listener, and
//!   the approvals they hold open.
//! * `hosts` – the SSH hosts the hosts API edits in `config.toml`.
//! * `push` – Web Push to subscribed browsers when a session wants attention.
//! * `web` – the REST API, the WebSocket and the embedded PWA.
//!
//! The wire types live in `redshell-protocol`; `docs/REMOTE.md` describes
//! running the server and the API.

mod agents;
mod auth;
mod bus;
pub mod cli;
pub mod config;
pub mod connections;
mod hosts;
mod push;
mod sessions;
mod store;
mod web;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};

use crate::agents::Approvals;
use crate::auth::Auth;
use crate::bus::Bus;
use crate::config::LiveSettings;
pub use crate::config::ServerConfig;
use crate::connections::{ConnectionLimit, Limits};
use crate::push::Push;
use crate::sessions::{Ctx, Sessions};
use crate::store::Store;
use crate::web::AppState;

pub use agents::{HOOK_URL_ENV, codex_hook};
pub use web::CSP;

/// Unix time in milliseconds.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// `text` cut to `chars` characters, with an ellipsis when it was longer.
pub(crate) fn truncate(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// `server` with the request timeouts of `limits`: hyper's own header
/// timeout (axum-server turns it off), and one for the first request, which
/// also covers a connection that never says which protocol it speaks.
fn limited(mut server: axum_server::Server<SocketAddr>, limits: &Limits) -> axum_server::Server<SocketAddr> {
    server.http_builder().http1().header_read_timeout(limits.request_timeout);
    server.first_request_timeout(limits.request_timeout)
}

/// A started server.
pub struct RunningServer {
    /// Where the public listener is bound.
    pub addr: SocketAddr,
    /// The loopback listener agent hooks post to.
    pub hook_addr: SocketAddr,
    app: web::Shared,
    handle: axum_server::Handle<SocketAddr>,
    serving: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    hooks: tokio::task::JoinHandle<()>,
    pushing: tokio::task::JoinHandle<()>,
}

impl RunningServer {
    /// Binds both listeners and starts serving. With no account yet, the
    /// setup link is logged.
    pub async fn start(config: ServerConfig) -> anyhow::Result<Self> {
        let config = Arc::new(config);
        let runtime_dir = config.runtime_dir();
        // Files of the last run are stale (and hold dead tokens).
        let _ = std::fs::remove_dir_all(&runtime_dir);
        std::fs::create_dir_all(&runtime_dir).with_context(|| format!("creating {}", runtime_dir.display()))?;
        config::restrict_dir(&runtime_dir)?;

        let store = Arc::new(Store::open(&config.database())?);
        store.end_orphaned_sessions()?;
        store.prune_expired_sessions()?;
        store.prune_audit_log()?;

        let bus = Bus::default();
        let hook_listener =
            tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.context("binding the hook listener")?;
        let hook_addr = hook_listener.local_addr()?;
        let ctx = Arc::new(Ctx {
            settings: LiveSettings::new(config.file(), config.settings.clone()),
            config_dir: config.dir.clone(),
            runtime_dir,
            bus: bus.clone(),
            store: store.clone(),
            approvals: Approvals::new(bus.clone()),
            runtime: tokio::runtime::Handle::current(),
            hook_addr,
            approval_timeout: config.approval_timeout,
        });
        let sessions = Arc::new(Sessions::new(ctx));
        let hook_router = agents::hooks::router(sessions.clone());
        let hooks = tokio::spawn(async move {
            if let Err(err) = axum::serve(hook_listener, hook_router).await {
                log::error!("hook listener: {err}");
            }
        });

        let listener =
            std::net::TcpListener::bind(config.listen).with_context(|| format!("listening on {}", config.listen))?;
        let addr = listener.local_addr()?;
        let auth = Auth::new(store.clone(), bus.clone(), config.base_url(addr), config.public_origin.as_deref());
        auth.announce_setup()?;
        let push = Arc::new(Push::new(store.clone(), config.public_origin.as_deref())?);
        let pushing = push.clone().spawn(&bus, sessions.clone());
        let app = Arc::new(AppState { config: config.clone(), auth, sessions, store, bus, push });
        let make_service = web::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let handle = axum_server::Handle::new();
        let limits = config.limits;
        let server = limited(axum_server::from_tcp(listener)?, &limits).handle(handle.clone());
        let counted = ConnectionLimit::new(limits.max_connections);
        let serving = match &config.tls {
            Some(tls) => {
                let loaded = RustlsConfig::from_pem_file(&tls.cert, &tls.key)
                    .await
                    .with_context(|| format!("loading {} and {}", tls.cert.display(), tls.key.display()))?;
                // HTTP/1.1 only: hyper's request timeouts are HTTP/1's, and an HTTP/2 connection
                // could stay open idle for as long as it likes.
                let mut rustls = (*loaded.get_inner()).clone();
                rustls.alpn_protocols = vec![b"http/1.1".to_vec()];
                let rustls = RustlsConfig::from_config(Arc::new(rustls));
                let tls = RustlsAcceptor::new(rustls).handshake_timeout(limits.handshake_timeout).acceptor(counted);
                tokio::spawn(server.acceptor(tls).serve(make_service))
            }
            None => tokio::spawn(server.acceptor(counted).serve(make_service)),
        };
        let scheme = if config.tls.is_some() { "https" } else { "http" };
        log::info!("redshell-server {} listening on {scheme}://{addr}", env!("CARGO_PKG_VERSION"));
        if config.assumed_local_proxy {
            log::warn!(
                "server.public_url is https but the server listens on loopback without TLS: assuming a TLS proxy on \
                 this machine and trusting X-Forwarded-For from 127.0.0.1 and ::1. If clients reach this port in \
                 another way, set server.trusted_proxies to the proxy's address."
            );
        }
        Ok(Self { addr, hook_addr, app, handle, serving: Some(serving), hooks, pushing })
    }

    /// The setup link while no account exists.
    pub fn setup_link(&self) -> anyhow::Result<Option<String>> {
        self.app.auth.announce_setup()
    }

    /// Runs until the listener stops (it only does on an error).
    pub async fn wait(&mut self) -> anyhow::Result<()> {
        if let Some(serving) = self.serving.take() {
            serving.await??;
        }
        Ok(())
    }

    /// Stops accepting, closes connections, kills every session.
    pub async fn shutdown(self) {
        self.handle.graceful_shutdown(Some(Duration::from_secs(2)));
        self.app.sessions.shutdown();
        self.hooks.abort();
        self.pushing.abort();
        if let Some(serving) = self.serving {
            let _ = serving.await;
        }
    }
}
