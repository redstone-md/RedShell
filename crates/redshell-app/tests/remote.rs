//! The server client against a real `redshell-server`, started in-process
//! on an ephemeral port: signing in, attaching and typing, the binary
//! framing, reconnecting and resyncing after the connection drops, sessions
//! that are gone, and a revoked device.
//!
//! Sessions run `sh`, so these tests are Unix only.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use parking_lot::Mutex;
use redshell_app::remote::{Api, ApiFailure, Event, ServerClient, ServerUrl, Sink, Status};
use redshell_protocol::{CreateSessionRequest, ErrorCode, ServerMessage, SignInRequest, Snapshot};
use redshell_server::{RunningServer, ServerConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

const PASSWORD: &str = "a long passphrase";
const WAIT: Duration = Duration::from_secs(15);

struct Harness {
    _dir: tempfile::TempDir,
    server: RunningServer,
}

impl Harness {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = "[server]\nlisten = \"127.0.0.1:0\"\n[ssh]\nimport_ssh_config = false\n\
                      [terminal]\nshell = \"/bin/sh\"\nshell_integration = false\n";
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        let server = RunningServer::start(ServerConfig::load(dir.path()).unwrap()).await.unwrap();
        let harness = Self { _dir: dir, server };
        harness.set_up_account().await;
        harness
    }

    fn url(&self) -> ServerUrl {
        ServerUrl::parse(&format!("http://{}", self.server.addr)).unwrap()
    }

    /// Creates the account through the one-time setup code.
    async fn set_up_account(&self) {
        let link = self.server.setup_link().unwrap().expect("no account yet");
        let code = link.split("code=").nth(1).unwrap().to_owned();
        let origin = format!("http://{}", self.server.addr);
        let body = serde_json::json!({"code": code, "username": "me", "password": PASSWORD});
        let response = reqwest::Client::new()
            .post(format!("{origin}/api/setup"))
            .header("origin", origin)
            .header("content-type", "application/json")
            .header(redshell_protocol::CHANGE_HEADER, redshell_protocol::CHANGE_HEADER_VALUE)
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{}", response.status());
    }

    /// A device token, as the sign-in dialog gets one.
    async fn sign_in(&self) -> Zeroizing<String> {
        let api = Api::new(self.url(), None);
        let request = SignInRequest {
            username: "me".into(),
            password: PASSWORD.into(),
            device_name: Some("test desktop".into()),
        };
        let signed_in = run(async move { api.sign_in(&request).await }).await.unwrap();
        Zeroizing::new(signed_in.device_token.expect("a device token"))
    }

    async fn shell(&self, token: &Zeroizing<String>) -> String {
        let api = Api::new(self.url(), Some(token.clone()));
        let request = CreateSessionRequest { cols: Some(80), rows: Some(24), ..Default::default() };
        run(async move { api.create_session(&request).await }).await.unwrap().id
    }
}

/// Runs a REST call on the client runtime, as the app does.
async fn run<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> T {
    redshell_app::remote::runtime::spawn(future).await
}

/// What a test sink saw, in order.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Snapshot(u16, u16),
    Output(Vec<u8>),
    Resized(u16, u16),
}

#[derive(Clone, Default)]
struct Probe(Arc<Mutex<Vec<Seen>>>);

impl Probe {
    fn output(&self) -> String {
        let seen = self.0.lock();
        let bytes: Vec<u8> = seen
            .iter()
            .flat_map(|s| match s {
                Seen::Output(bytes) => bytes.clone(),
                _ => Vec::new(),
            })
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn snapshots(&self) -> usize {
        self.0.lock().iter().filter(|s| matches!(s, Seen::Snapshot(..))).count()
    }

    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !done(self) {
            assert!(tokio::time::Instant::now() < deadline, "{what}: saw {:?}", self.0.lock());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Sink for Probe {
    fn snapshot(&mut self, snapshot: &Snapshot) {
        self.0.lock().push(Seen::Snapshot(snapshot.cols, snapshot.rows));
    }
    fn output(&mut self, bytes: &[u8]) {
        self.0.lock().push(Seen::Output(bytes.to_vec()));
    }
    fn resized(&mut self, cols: u16, rows: u16) {
        self.0.lock().push(Seen::Resized(cols, rows));
    }
}

/// The next event `pick` takes, skipping the others.
async fn next<T>(events: &mut UnboundedReceiver<Event>, what: &str, pick: impl Fn(Event) -> Option<T>) -> T {
    let found = tokio::time::timeout(WAIT, async {
        while let Some(event) = events.next().await {
            if let Some(found) = pick(event) {
                return Some(found);
            }
        }
        None
    });
    found.await.unwrap_or_else(|_| panic!("no {what} in time")).unwrap_or_else(|| panic!("events ended before {what}"))
}

fn status(event: Event) -> Option<Status> {
    match event {
        Event::Status(status) => Some(status),
        _ => None,
    }
}

async fn connected(events: &mut UnboundedReceiver<Event>) {
    next(events, "connected", |e| status(e).filter(|s| matches!(s, Status::Connected { .. }))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn attaches_types_and_follows_the_session_list() {
    let h = Harness::start().await;
    let token = h.sign_in().await;
    let session = h.shell(&token).await;

    let (client, mut events) = ServerClient::start(h.url());
    client.set_token(Some(token.clone()));
    connected(&mut events).await;
    let listed = next(&mut events, "the session list", |e| match e {
        Event::Message(message) => match *message {
            ServerMessage::Sessions { sessions } => Some(sessions),
            _ => None,
        },
        _ => None,
    })
    .await;
    assert!(listed.iter().any(|s| s.id == session));

    // Attaching at the session's own size, then typing in binary frames.
    let probe = Probe::default();
    let id = client.attach(&session, None, Box::new(probe.clone()));
    probe.until("a snapshot", |p| p.snapshots() == 1).await;
    assert_eq!(probe.0.lock()[0], Seen::Snapshot(80, 24));
    client.input(id, b"echo hello-$((40+2))\r");
    probe.until("the echo", |p| p.output().contains("hello-42")).await;

    // The view's size is passed on; the session follows its first client.
    client.resize(id, 100, 30);
    probe.until("the resize", |p| p.0.lock().contains(&Seen::Resized(100, 30))).await;

    // A rename comes back as an update of the list.
    client.send(redshell_protocol::ClientMessage::Rename { session: session.clone(), name: Some("build".into()) });
    let renamed = next(&mut events, "the rename", |e| match e {
        Event::Message(message) => match *message {
            ServerMessage::SessionUpdated { session } => session.name,
            _ => None,
        },
        _ => None,
    })
    .await;
    assert_eq!(renamed, "build");

    // A session started while connected is attached once it is listed.
    let fresh = h.shell(&token).await;
    let probe = Probe::default();
    client.attach(&fresh, None, Box::new(probe.clone()));
    probe.until("the new session's snapshot", |p| p.snapshots() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_and_resyncs_after_the_connection_drops() {
    let h = Harness::start().await;
    let token = h.sign_in().await;
    let session = h.shell(&token).await;
    let relay = Relay::start(h.server.addr).await;

    let url = ServerUrl::parse(&format!("http://{}", relay.addr)).unwrap();
    let (client, mut events) = ServerClient::start(url);
    client.set_token(Some(token));
    connected(&mut events).await;
    let probe = Probe::default();
    let id = client.attach(&session, Some((80, 24)), Box::new(probe.clone()));
    probe.until("the first snapshot", |p| p.snapshots() == 1).await;

    relay.drop_connections();
    next(&mut events, "reconnecting", |e| status(e).filter(|s| matches!(s, Status::Reconnecting { .. }))).await;
    connected(&mut events).await;
    // Attached again: a fresh snapshot, and typing reaches the session.
    probe.until("a second snapshot", |p| p.snapshots() == 2).await;
    client.input(id, b"echo back-$((1+1))\r");
    probe.until("the echo after reconnecting", |p| p.output().contains("back-2")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn attachments_of_sessions_that_are_gone_end() {
    let h = Harness::start().await;
    let token = h.sign_in().await;
    let session = h.shell(&token).await;
    let (client, mut events) = ServerClient::start(h.url());

    // A restored tab of a session that is gone: it ends once the server
    // listed its sessions.
    let missing = client.attach("no-such-session", None, Box::new(Probe::default()));
    client.set_token(Some(token.clone()));
    let ended = next(&mut events, "the end of the missing one", |e| match e {
        Event::Ended { attachment, session } => Some((attachment, session)),
        _ => None,
    })
    .await;
    assert_eq!(ended, (missing, "no-such-session".to_owned()));

    // Killed while attached: the server lets the channel go.
    let probe = Probe::default();
    let attached = client.attach(&session, None, Box::new(probe.clone()));
    probe.until("a snapshot", |p| p.snapshots() == 1).await;
    let api = Api::new(h.url(), Some(token));
    let id = session.clone();
    run(async move { api.kill_session(&id).await }).await.unwrap();
    let ended = next(&mut events, "the end of the killed one", |e| match e {
        Event::Ended { attachment, .. } => Some(attachment),
        _ => None,
    })
    .await;
    assert_eq!(ended, attached);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_device_is_signed_out() {
    let h = Harness::start().await;
    let token = h.sign_in().await;
    let (client, mut events) = ServerClient::start(h.url());
    client.set_token(Some(token.clone()));
    connected(&mut events).await;

    // Signing out revokes the token: the open socket closes with 4001.
    let api = Api::new(h.url(), Some(token.clone()));
    run(async move { api.sign_out().await }).await.unwrap();
    next(&mut events, "signed out", |e| status(e).filter(|s| *s == Status::Unauthorized)).await;

    // The revoked token is refused at the upgrade, and by the API.
    client.set_token(Some(token.clone()));
    next(&mut events, "refused again", |e| status(e).filter(|s| *s == Status::Unauthorized)).await;
    let api = Api::new(h.url(), Some(token));
    let refused = run(async move { api.sessions().await }).await.unwrap_err();
    assert_eq!(refused.code(), Some(ErrorCode::Unauthorized));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_and_an_unreachable_server_say_so() {
    let h = Harness::start().await;
    let api = Api::new(h.url(), None);
    let request = SignInRequest { username: "me".into(), password: "wrong".into(), device_name: Some("x".into()) };
    let refused = run(async move { api.sign_in(&request).await }).await.unwrap_err();
    assert_eq!(refused.code(), Some(ErrorCode::InvalidCredentials));

    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let api = Api::new(ServerUrl::parse(&format!("http://{closed}")).unwrap(), None);
    let failure = run(async move { api.info().await }).await.unwrap_err();
    assert!(matches!(failure, ApiFailure::Unreachable(_)), "{failure:?}");
}

/// A TCP relay in front of the server whose connections can be cut, as a
/// network that drops them.
struct Relay {
    addr: std::net::SocketAddr,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
    _accept: JoinHandle<()>,
}

impl Relay {
    async fn start(server: std::net::SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
        let tracked = connections.clone();
        let accept = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                let pipe = tokio::spawn(async move {
                    if let Ok(mut outbound) = TcpStream::connect(server).await {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
                tracked.lock().push(pipe);
            }
        });
        Self { addr, connections, _accept: accept }
    }

    fn drop_connections(&self) {
        for pipe in self.connections.lock().drain(..) {
            pipe.abort();
        }
    }
}
