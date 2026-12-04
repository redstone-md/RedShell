//! The RedShell servers of `[[remote.servers]]`, app-wide (a GPUI
//! global): a [`ServerClient`] for each, where it is, the sessions and
//! approvals it lists, and signing in and out.
//!
//! A server's device token lives in the system keychain under its address
//! and is read when the server is added to the list (at start, or when the
//! settings change). A server without one is signed out; it is asked what
//! it is, so the Servers page can tell an unreachable server or one of
//! another protocol version. Without a working keychain a token lasts until
//! RedShell quits.
//!
//! Windows follow attachments whose session is gone through
//! [`Servers::take_changes`] (one consumer).
//!

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{App, AppContext as _, AsyncApp, Global, Task};
use redshell_app::remote::{
    Api, ApiFailure, AttachmentId, Event, ServerClient, ServerUrl, Status, UrlError, device_name, runtime,
};
use redshell_app::secrets::server_token_account;
use redshell_core::settings::{RemoteServer, SidebarSection};
use redshell_protocol::{
    AgentState, Approval, PROTOCOL_VERSION, ServerInfo, ServerMessage, SessionInfo, SignInRequest, User,
};
use zeroize::Zeroizing;

use crate::state::{AppState, update_settings};

/// Where a server is, as the Servers page and the sidebar say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    /// Its address in `config.toml` is not one RedShell connects to.
    Refused(UrlError),
    /// Being looked up (its token, or what it is).
    Checking,
    /// No device token; `revoked` when the server refused the last one.
    SignedOut {
        revoked: bool,
    },
    Connecting,
    Connected(User),
    Unreachable(String),
    /// The server speaks protocol version `server`, not this RedShell's.
    Mismatch {
        server: u32,
    },
}

impl ServerState {
    /// A short label for it.
    pub fn label(&self) -> String {
        match self {
            Self::Refused(_) => "Address refused".into(),
            Self::Checking => "Checking…".into(),
            Self::SignedOut { revoked: false } => "Signed out".into(),
            Self::SignedOut { revoked: true } => "Signed out by the server".into(),
            Self::Connecting => "Connecting…".into(),
            Self::Connected(user) => format!("Connected as {}", user.username),
            Self::Unreachable(_) => "Unreachable".into(),
            Self::Mismatch { .. } => "Protocol mismatch".into(),
        }
    }

    /// What the label leaves out, if anything.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Refused(why) => Some(why.to_string()),
            Self::SignedOut { revoked: true } => {
                Some("This device was signed out on the server. Sign in again.".into())
            }
            Self::Unreachable(why) => Some(why.clone()),
            Self::Mismatch { server } => Some(format!(
                "The server speaks protocol version {server} and this RedShell version {PROTOCOL_VERSION}. Update \
                 the older one."
            )),
            _ => None,
        }
    }
}

/// Something a window may have to show.
#[derive(Debug, Clone)]
pub enum ServerChange {
    /// An attachment ended because its session is gone.
    Ended { server: String, attachment: AttachmentId },
    /// Sessions of the server were listed or changed (title, name, folder).
    Sessions { server: String },
    /// A session's agent asks for an approval or for input.
    Attention { server: String, session: String, title: String, detail: Option<String> },
}

/// One server of the list.
pub struct Server {
    pub name: String,
    /// Its address as `config.toml` has it, which names it.
    pub key: String,
    url: Option<ServerUrl>,
    client: Option<ServerClient>,
    token: Option<Zeroizing<String>>,
    pub state: ServerState,
    /// What it lists, while connected.
    pub sessions: Vec<SessionInfo>,
    /// Approvals waiting for an answer.
    pub approvals: Vec<Approval>,
    _events: Option<Task<()>>,
}

impl Server {
    /// Its address, unless it was refused.
    pub fn url(&self) -> Option<&ServerUrl> {
        self.url.as_ref()
    }

    /// Whether this device has a token for it.
    pub fn signed_in(&self) -> bool {
        self.token.is_some()
    }

    /// Whether signing in is what it needs: a valid address, no token.
    pub fn needs_sign_in(&self) -> bool {
        self.client.is_some() && self.token.is_none()
    }

    /// The connection, for attaching sessions; there is one while the
    /// address is valid, signed in or not.
    pub fn client(&self) -> Option<&ServerClient> {
        self.client.as_ref()
    }

    /// The REST API as this device, while signed in.
    pub fn api(&self) -> Option<Api> {
        Some(Api::new(self.url.clone()?, Some(self.token.clone()?)))
    }

    /// The oldest approval waiting in `session`.
    pub fn approval_of(&self, session: &str) -> Option<&Approval> {
        self.approvals.iter().filter(|a| a.session == session).min_by_key(|a| a.created_at)
    }

    /// Lists `session`, or updates it when listed.
    fn list(&mut self, session: SessionInfo) {
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(listed) => *listed = session,
            None => self.sessions.push(session),
        }
    }

    pub fn session(&self, id: &str) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// What a session is called: its name, else its title.
    pub fn session_title(session: &SessionInfo) -> String {
        session.name.clone().unwrap_or_else(|| session.title.clone())
    }
}

pub struct Servers {
    servers: Vec<Server>,
    changes: UnboundedSender<ServerChange>,
    receiver: Option<UnboundedReceiver<ServerChange>>,
}

impl Global for Servers {}

impl Servers {
    pub fn init(cx: &mut App) {
        let (changes, receiver) = unbounded();
        cx.set_global(Self { servers: Vec::new(), changes, receiver: Some(receiver) });
        Self::reconcile(cx);
    }

    /// What windows have to show, as it comes; the first caller gets it.
    pub fn take_changes(cx: &mut App) -> Option<UnboundedReceiver<ServerChange>> {
        cx.global_mut::<Self>().receiver.take()
    }

    pub fn all(cx: &App) -> &[Server] {
        &cx.global::<Self>().servers
    }

    pub fn get<'a>(key: &str, cx: &'a App) -> Option<&'a Server> {
        Self::all(cx).iter().find(|s| s.key == key)
    }

    fn get_mut<'a>(key: &str, cx: &'a mut App) -> Option<&'a mut Server> {
        cx.global_mut::<Self>().servers.iter_mut().find(|s| s.key == key)
    }

    /// Makes the list match `[[remote.servers]]`: new servers start (and
    /// look for their token), removed ones disconnect.
    pub fn reconcile(cx: &mut App) {
        let configured = cx.global::<AppState>().settings.remote.servers.clone();
        let keys: Vec<String> = configured.iter().map(|s| key_of(&s.url)).collect();
        let mut servers = std::mem::take(&mut cx.global_mut::<Self>().servers);
        servers.retain(|s| keys.contains(&s.key));
        let mut started = Vec::new();
        let list = configured
            .iter()
            .zip(keys)
            .map(|(entry, key)| match servers.iter().position(|s| s.key == key) {
                Some(i) => {
                    let mut server = servers.swap_remove(i);
                    server.name = display_name(entry);
                    server
                }
                None => {
                    started.push(key.clone());
                    Self::start(entry, key, cx)
                }
            })
            .collect();
        cx.global_mut::<Self>().servers = list;
        for key in started {
            Self::load_token(key, cx);
        }
        cx.refresh_windows();
    }

    fn start(entry: &RemoteServer, key: String, cx: &mut App) -> Server {
        let name = display_name(entry);
        let url = ServerUrl::parse(&entry.url);
        let (url, state) = match url {
            Ok(url) => (Some(url), ServerState::Checking),
            Err(why) => (None, ServerState::Refused(why)),
        };
        let (client, events) = match &url {
            Some(url) => {
                let (client, events) = ServerClient::start(url.clone());
                (Some(client), Some(Self::follow(key.clone(), events, cx)))
            }
            None => (None, None),
        };
        Server {
            name,
            key,
            url,
            client,
            token: None,
            state,
            sessions: Vec::new(),
            approvals: Vec::new(),
            _events: events,
        }
    }

    /// Applies a client's events as they come.
    fn follow(key: String, mut events: UnboundedReceiver<Event>, cx: &mut App) -> Task<()> {
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(event) = events.next().await {
                if cx.update(|cx| Self::apply(&key, event, cx)).is_err() {
                    break;
                }
            }
        })
    }

    /// Reads the server's token from the keychain, then connects with it
    /// or finds out what the server is.
    fn load_token(key: String, cx: &mut App) {
        let secrets = cx.global::<AppState>().secrets.clone();
        let account = key.clone();
        let read = cx.background_spawn(async move { secrets.server_token(&account) });
        cx.spawn(async move |cx: &mut AsyncApp| {
            let token = read.await;
            cx.update(|cx| match token {
                Some(token) => Self::connect(&key, token, cx),
                None => Self::check(&key, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Connects server `key` with `token`, kept in memory for this run.
    fn connect(key: &str, token: Zeroizing<String>, cx: &mut App) {
        let Some(server) = Self::get_mut(key, cx) else { return };
        if let Some(client) = &server.client {
            client.set_token(Some(token.clone()));
            server.token = Some(token);
            server.state = ServerState::Connecting;
        }
        cx.refresh_windows();
    }

    /// Asks a signed-out server what it is.
    pub fn check(key: &str, cx: &mut App) {
        let Some(url) = Self::get(key, cx).and_then(|s| s.url.clone()) else { return };
        let api = Api::new(url, None);
        let info = runtime::spawn(async move { api.info().await });
        let key = key.to_owned();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let info = info.await;
            cx.update(|cx| {
                let Some(server) = Self::get_mut(&key, cx).filter(|s| s.token.is_none()) else { return };
                let revoked = matches!(server.state, ServerState::SignedOut { revoked: true });
                server.state = match info {
                    Ok(ServerInfo { protocol_version, .. }) if protocol_version != PROTOCOL_VERSION => {
                        ServerState::Mismatch { server: protocol_version }
                    }
                    Ok(_) => ServerState::SignedOut { revoked },
                    Err(failure) => ServerState::Unreachable(failure.to_string()),
                };
                cx.refresh_windows();
            })
            .ok();
        })
        .detach();
    }

    fn apply(key: &str, event: Event, cx: &mut App) {
        let changes = cx.global::<Self>().changes.clone();
        let Some(server) = Self::get_mut(key, cx) else { return };
        let mut forget_token = false;
        match event {
            Event::Status(status) => {
                server.state = match status {
                    Status::SignedOut => ServerState::SignedOut { revoked: false },
                    Status::Connecting => ServerState::Connecting,
                    Status::Connected { user } => ServerState::Connected(user),
                    Status::Reconnecting { error } => ServerState::Unreachable(error),
                    Status::Unauthorized => {
                        forget_token = server.token.take().is_some();
                        ServerState::SignedOut { revoked: true }
                    }
                    Status::ProtocolMismatch { server } => ServerState::Mismatch { server },
                };
                if !matches!(server.state, ServerState::Connected(_) | ServerState::Unreachable(_)) {
                    server.sessions.clear();
                    server.approvals.clear();
                }
            }
            Event::Ended { attachment, .. } => {
                let _ = changes.unbounded_send(ServerChange::Ended { server: key.to_owned(), attachment });
            }
            Event::Message(message) => {
                for change in Self::receive(server, *message) {
                    let _ = changes.unbounded_send(change);
                }
            }
        }
        if forget_token {
            let secrets = cx.global::<AppState>().secrets.clone();
            let account = server_token_account(key);
            cx.background_spawn(async move { secrets.forget(&account) }).detach();
        }
        cx.refresh_windows();
    }

    /// Keeps `server`'s lists up to date; returns what windows have to show
    /// of it.
    fn receive(server: &mut Server, message: ServerMessage) -> Vec<ServerChange> {
        let key = server.key.clone();
        let sessions_changed = ServerChange::Sessions { server: key.clone() };
        match message {
            ServerMessage::Sessions { sessions } => {
                server.sessions = sessions;
                vec![sessions_changed]
            }
            ServerMessage::SessionUpdated { session } => {
                let before = server.session(&session.id).and_then(|s| s.agent_state);
                let asks = session.agent_state == Some(AgentState::NeedsInput) && before != session.agent_state;
                let attention = asks.then(|| ServerChange::Attention {
                    server: key,
                    session: session.id.clone(),
                    title: format!("{} needs input", Server::session_title(&session)),
                    detail: session.last_message.clone(),
                });
                server.list(session);
                [sessions_changed].into_iter().chain(attention).collect()
            }
            ServerMessage::SessionRemoved { id } => {
                server.sessions.retain(|s| s.id != id);
                server.approvals.retain(|a| a.session != id);
                Vec::new()
            }
            ServerMessage::Approvals { approvals } => {
                server.approvals = approvals;
                Vec::new()
            }
            ServerMessage::ApprovalRequested { approval } => {
                let title = match server.session(&approval.session) {
                    Some(session) => format!("{} asks to use {}", Server::session_title(session), approval.tool),
                    None => format!("An agent asks to use {}", approval.tool),
                };
                let attention = ServerChange::Attention {
                    server: key,
                    session: approval.session.clone(),
                    title,
                    detail: Some(approval.summary.clone()).filter(|s| !s.is_empty()),
                };
                server.approvals.retain(|a| a.id != approval.id);
                server.approvals.push(approval);
                vec![attention]
            }
            ServerMessage::ApprovalResolved { id, .. } => {
                server.approvals.retain(|a| a.id != id);
                Vec::new()
            }
            ServerMessage::Error { message, .. } => {
                log::warn!("{key}: {message}");
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// A session this device just started, listed before the server says
    /// so, for its tab to know it.
    pub fn started(key: &str, session: SessionInfo, cx: &mut App) {
        if let Some(server) = Self::get_mut(key, cx) {
            server.list(session);
        }
    }

    /// Signs in to server `key` as this device with a name and password.
    pub fn sign_in(
        key: &str,
        username: String,
        password: Zeroizing<String>,
        cx: &mut App,
    ) -> Task<Result<(), ApiFailure>> {
        let Some(url) = Self::get(key, cx).and_then(|s| s.url.clone()) else {
            return Task::ready(Err(ApiFailure::Unexpected("no such server".into())));
        };
        let api = Api::new(url, None);
        let request =
            SignInRequest { username, password: password.as_str().to_owned(), device_name: Some(device_name()) };
        let signing_in = runtime::spawn(async move { api.sign_in(&request).await });
        let key = key.to_owned();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let response = signing_in.await?;
            let token = response.device_token.ok_or_else(|| ApiFailure::Unexpected("no device token".into()))?;
            cx.update(|cx| Self::signed_in(&key, Zeroizing::new(token), cx))
                .map_err(|_| ApiFailure::Unexpected("RedShell is closing".into()))
        })
    }

    /// Keeps a new device token and connects with it.
    pub fn signed_in(key: &str, token: Zeroizing<String>, cx: &mut App) {
        let secrets = cx.global::<AppState>().secrets.clone();
        let (account, stored) = (key.to_owned(), token.clone());
        cx.background_spawn(async move {
            if let Err(err) = secrets.set_server_token(&account, &stored) {
                log::warn!("the token of {account} lasts until RedShell quits: {err:#}");
            }
        })
        .detach();
        Self::connect(key, token, cx);
    }

    /// Signs this device out of server `key`: the server revokes its token
    /// (when it can be reached) and the keychain forgets it. Resolves to
    /// whether the server was told.
    pub fn sign_out(key: &str, cx: &mut App) -> Task<bool> {
        let Some(server) = Self::get_mut(key, cx) else { return Task::ready(true) };
        let api = server.api();
        server.token = None;
        if let Some(client) = &server.client {
            client.set_token(None);
        }
        let secrets = cx.global::<AppState>().secrets.clone();
        let account = server_token_account(key);
        cx.background_spawn(async move { secrets.forget(&account) }).detach();
        let Some(api) = api else { return Task::ready(true) };
        let revoking = runtime::spawn(async move { api.sign_out().await });
        cx.background_spawn(async move {
            match revoking.await {
                Ok(()) => true,
                Err(err) => {
                    log::warn!("signing out: {err}");
                    false
                }
            }
        })
    }

    /// Adds a server to `[[remote.servers]]`; its name defaults to its host.
    pub fn add(name: &str, url: &str, cx: &mut App) -> Result<String, String> {
        let url = ServerUrl::parse(url).map_err(|e| e.to_string())?;
        if Self::get(url.as_str(), cx).is_some() {
            return Err("This server is in the list already.".into());
        }
        let name = Some(name.trim()).filter(|n| !n.is_empty()).map_or_else(|| url.host(), str::to_owned);
        let entry = RemoteServer { name, url: url.as_str().to_owned() };
        update_settings(cx, |s| {
            // The first server brings its sidebar section.
            if s.remote.servers.is_empty() {
                s.appearance.set_sidebar_section(SidebarSection::Servers, true);
            }
            s.remote.servers.push(entry);
        });
        Ok(url.as_str().to_owned())
    }

    /// Signs out of server `key` and takes it off the list.
    pub fn remove(key: &str, cx: &mut App) {
        Self::sign_out(key, cx).detach();
        let key = key.to_owned();
        update_settings(cx, |s| s.remote.servers.retain(|server| key_of(&server.url) != key));
    }
}

/// What names a configured server: its normalised address, or the text of
/// one RedShell refuses.
fn key_of(url: &str) -> String {
    ServerUrl::parse(url).map_or_else(|_| url.trim().to_owned(), |url| url.as_str().to_owned())
}

fn display_name(entry: &RemoteServer) -> String {
    let name = entry.name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    ServerUrl::parse(&entry.url).map_or_else(|_| entry.url.clone(), |url| url.host())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_named_by_their_normalised_address() {
        assert_eq!(key_of("Box.example.ts.net/"), "https://box.example.ts.net");
        assert_eq!(key_of(" http://box.lan "), "http://box.lan", "refused addresses keep their text");
        let unnamed = RemoteServer { name: " ".into(), url: "https://box.example.ts.net:8443".into() };
        assert_eq!(display_name(&unnamed), "box.example.ts.net:8443");
    }

    #[test]
    fn states_say_what_to_do() {
        assert_eq!(ServerState::SignedOut { revoked: false }.label(), "Signed out");
        assert!(ServerState::SignedOut { revoked: true }.detail().unwrap().contains("Sign in again"));
        let mismatch = ServerState::Mismatch { server: PROTOCOL_VERSION + 1 }.detail().unwrap();
        assert!(mismatch.contains(&format!("version {}", PROTOCOL_VERSION + 1)));
        let user = User { id: 1, username: "me".into(), created_at: 0 };
        assert_eq!(ServerState::Connected(user).label(), "Connected as me");
    }
}
