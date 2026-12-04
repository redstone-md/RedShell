//! The WebSocket of one server (`/api/ws`): the session list, agent
//! activity, and the terminal streams of attached sessions, over one
//! connection that comes back by itself.
//!
//! A [`ServerClient`] runs on the client runtime. Once it has a device
//! token it connects, subscribes to sessions and events, and keeps the
//! connection up: a dropped connection is retried with exponential backoff
//! and jitter ([`backoff`]). After every (re)connect the server lists its
//! sessions; then every attachment is attached again and starts over from
//! a fresh snapshot, and those whose session is no longer listed end. An
//! attachment made while connected waits for its session to be listed (a
//! session just started may not be yet).
//! The server closing the socket with 4001, or refusing the upgrade with
//! 401, means the token was revoked: the client stops until it gets a new
//! one.
//!
//! Terminal bytes never leave the client's thread on their way to an
//! attachment's [`Sink`]; everything else comes out as [`Event`]s.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{SinkExt as _, StreamExt as _};
use redshell_protocol::{ClientMessage, PROTOCOL_VERSION, ServerMessage, Snapshot, User, frame, unframe};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use zeroize::Zeroizing;

use super::api::describe;
use super::{ServerUrl, runtime};

/// The close code of a socket whose credential was revoked.
pub const CLOSE_UNAUTHORIZED: u16 = 4001;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The server pings every 30 seconds; a connection silent for longer than
/// two of those is gone.
const SILENCE: Duration = Duration::from_secs(75);
const BASE_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(10);

/// Identifies one attachment of a client.
pub type AttachmentId = u64;

/// Where an attached session's terminal goes. Called on the client's
/// thread, in the order the server sent things; dropped when the
/// attachment ends.
pub trait Sink: Send + 'static {
    /// Reset the terminal, size it to `snapshot.cols` × `snapshot.rows` and
    /// write `snapshot.data`.
    fn snapshot(&mut self, snapshot: &Snapshot);
    /// Program output.
    fn output(&mut self, bytes: &[u8]);
    /// The session took another size.
    fn resized(&mut self, cols: u16, rows: u16);
}

/// Where the connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No token: nothing to connect with.
    SignedOut,
    Connecting,
    Connected {
        user: User,
    },
    /// The connection failed or dropped; the next attempt is on its way.
    Reconnecting {
        error: String,
    },
    /// The server refused the token: the device was revoked.
    Unauthorized,
    /// The server speaks protocol version `server`, not this client's.
    ProtocolMismatch {
        server: u32,
    },
}

#[derive(Debug, Clone)]
pub enum Event {
    Status(Status),
    /// The session list, approvals, agent events and errors, as the server
    /// sent them.
    Message(Box<ServerMessage>),
    /// An attachment ended without being detached: its session is gone.
    Ended {
        attachment: AttachmentId,
        session: String,
    },
}

enum Command {
    Token(Option<Zeroizing<String>>),
    Attach { id: AttachmentId, session: String, size: Option<(u16, u16)>, sink: Box<dyn Sink> },
    Detach(AttachmentId),
    Input(AttachmentId, Vec<u8>),
    Resize(AttachmentId, u16, u16),
    Send(ClientMessage),
}

/// The handle of one server's connection; clones share it. The connection
/// ends when the last handle is dropped.
#[derive(Clone)]
pub struct ServerClient {
    commands: UnboundedSender<Command>,
    ids: Arc<AtomicU64>,
}

impl ServerClient {
    /// Starts the client for `url`, signed out; its events come out of the
    /// receiver.
    pub fn start(url: ServerUrl) -> (Self, UnboundedReceiver<Event>) {
        let (commands, receiver) = unbounded();
        let (events, events_out) = unbounded();
        let connection = Connection {
            url,
            commands: receiver,
            events,
            token: None,
            attachments: BTreeMap::new(),
            channels: HashMap::new(),
            listed: None,
        };
        runtime::detach(connection.run());
        (Self { commands, ids: Arc::new(AtomicU64::new(1)) }, events_out)
    }

    /// Connects with `token`, or disconnects with `None`.
    pub fn set_token(&self, token: Option<Zeroizing<String>>) {
        self.command(Command::Token(token));
    }

    /// Streams `session` into `sink` from the next (re)connect on, at
    /// `size` when known (else the session's own).
    pub fn attach(&self, session: &str, size: Option<(u16, u16)>, sink: Box<dyn Sink>) -> AttachmentId {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        self.command(Command::Attach { id, session: session.to_owned(), size, sink });
        id
    }

    /// Stops streaming; the session keeps running.
    pub fn detach(&self, id: AttachmentId) {
        self.command(Command::Detach(id));
    }

    /// Input for an attached session. Dropped while it is not attached.
    pub fn input(&self, id: AttachmentId, bytes: &[u8]) {
        self.command(Command::Input(id, bytes.to_vec()));
    }

    /// The size the attachment's view wants.
    pub fn resize(&self, id: AttachmentId, cols: u16, rows: u16) {
        self.command(Command::Resize(id, cols, rows));
    }

    /// Sends `message` while connected.
    pub fn send(&self, message: ClientMessage) {
        self.command(Command::Send(message));
    }

    fn command(&self, command: Command) {
        // Only fails once the connection task ended with the runtime.
        let _ = self.commands.unbounded_send(command);
    }
}

/// The delay before reconnect attempt `attempt` (from 0): exponential up
/// to [`MAX_DELAY`], with the upper half random so clients spread out.
/// `random` is in `0.0..=1.0`.
pub fn backoff(attempt: u32, random: f64) -> Duration {
    let ceiling = BASE_DELAY.saturating_mul(1 << attempt.min(16)).min(MAX_DELAY);
    ceiling / 2 + ceiling.mul_f64(random.clamp(0.0, 1.0)) / 2
}

fn random() -> f64 {
    getrandom::u32().map_or(0.5, |n| f64::from(n) / f64::from(u32::MAX))
}

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Attachment {
    session: String,
    /// The size its view wants, once it said.
    size: Option<(u16, u16)>,
    channel: Option<u16>,
    /// `attach` was sent on this connection and not answered yet.
    requested: bool,
    sink: Box<dyn Sink>,
}

/// Why a connection ended, and so what comes next.
enum Ending {
    /// Every handle is gone.
    Stopped,
    /// The token changed: connect again now (or wait for one).
    Retry,
    Unauthorized,
    Mismatch(u32),
    Lost(String),
}

/// What handling a command asks of the connection.
enum Next {
    Continue,
    /// The token changed.
    Reconnect,
}

struct Connection {
    url: ServerUrl,
    commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    token: Option<Zeroizing<String>>,
    /// In the order they were made, which is the order `attached` answers.
    attachments: BTreeMap<AttachmentId, Attachment>,
    channels: HashMap<u16, AttachmentId>,
    /// The sessions the server listed on this connection, with their size.
    listed: Option<HashMap<String, (u16, u16)>>,
}

impl Connection {
    async fn run(mut self) {
        let mut attempt = 0;
        loop {
            if self.token.is_none() && !self.wait(None).await {
                return;
            }
            if attempt == 0 {
                self.status(Status::Connecting);
            }
            let connected = match self.request() {
                Ok(request) => connect(request).await,
                Err(ending) => Err(ending),
            };
            let ending = match connected {
                Ok(socket) => {
                    let (ending, greeted) = self.serve(socket).await;
                    if greeted {
                        attempt = 0;
                    }
                    ending
                }
                Err(ending) => ending,
            };
            self.disconnected();
            match ending {
                Ending::Stopped => return,
                Ending::Retry => attempt = 0,
                Ending::Unauthorized => {
                    self.token = None;
                    self.status(Status::Unauthorized);
                    attempt = 0;
                }
                Ending::Mismatch(server) => {
                    self.token = None;
                    self.status(Status::ProtocolMismatch { server });
                    attempt = 0;
                }
                Ending::Lost(error) => {
                    self.status(Status::Reconnecting { error });
                    let delay = backoff(attempt, random());
                    attempt = attempt.saturating_add(1);
                    if !self.wait(Some(delay)).await {
                        return;
                    }
                }
            }
        }
    }

    /// Handles commands while offline, until `delay` passed (or, without
    /// one, a token came) or the token changed; `false` once every handle
    /// is gone.
    async fn wait(&mut self, delay: Option<Duration>) -> bool {
        let until = delay.map(|d| Instant::now() + d);
        loop {
            let command = match until {
                Some(until) => tokio::select! {
                    command = self.commands.next() => command,
                    () = tokio::time::sleep_until(until) => return true,
                },
                None => self.commands.next().await,
            };
            let Some(command) = command else { return false };
            if let Next::Reconnect = self.command(command, &mut Vec::new())
                && self.token.is_some()
            {
                return true;
            }
        }
    }

    /// The upgrade request, signed with the token.
    fn request(&self) -> Result<Request, Ending> {
        let token = self.token.as_ref().ok_or(Ending::Retry)?;
        let mut request = self.url.websocket().as_str().into_client_request().map_err(|e| lost(&e))?;
        let bearer = HeaderValue::from_str(&format!("Bearer {}", token.as_str())).map_err(|e| lost(&e))?;
        request.headers_mut().insert(header::AUTHORIZATION, bearer);
        request
            .headers_mut()
            .insert(header::USER_AGENT, HeaderValue::from_static(concat!("RedShell/", env!("CARGO_PKG_VERSION"))));
        Ok(request)
    }

    /// Runs one connection until it ends; also says whether the server
    /// greeted this client (so the backoff starts over).
    async fn serve(&mut self, socket: Socket) -> (Ending, bool) {
        let (mut write, mut read) = socket.split();
        let mut out = vec![json(&ClientMessage::Subscribe { sessions: true, events: true })];
        let mut greeted = false;
        let mut deadline = Instant::now() + SILENCE;
        loop {
            for message in out.drain(..) {
                if let Err(err) = write.feed(message).await {
                    return (Ending::Lost(describe(&err)), greeted);
                }
            }
            if let Err(err) = write.flush().await {
                return (Ending::Lost(describe(&err)), greeted);
            }
            tokio::select! {
                incoming = read.next() => {
                    deadline = Instant::now() + SILENCE;
                    match incoming {
                        Some(Ok(Message::Text(text))) => match serde_json::from_str::<ServerMessage>(&text) {
                            Ok(message) => {
                                if let Err(ending) = self.receive(message, &mut out, &mut greeted) {
                                    let _ = write.send(Message::Close(None)).await;
                                    return (ending, greeted);
                                }
                            }
                            Err(err) => log::warn!("{}: unreadable message: {err}", self.url),
                        },
                        Some(Ok(Message::Binary(bytes))) => self.output(&bytes),
                        Some(Ok(Message::Close(frame))) => return (closed(frame), greeted),
                        // Pings are answered on the next flush, at the top of the loop.
                        Some(Ok(_)) => {}
                        Some(Err(err)) => return (Ending::Lost(describe(&err)), greeted),
                        None => return (Ending::Lost("the connection closed".into()), greeted),
                    }
                }
                command = self.commands.next() => {
                    let Some(command) = command else {
                        let _ = write.send(Message::Close(None)).await;
                        return (Ending::Stopped, greeted);
                    };
                    match self.command(command, &mut out) {
                        Next::Continue if greeted => self.attach_listed(&mut out, false),
                        Next::Continue => {}
                        Next::Reconnect => {
                            let _ = write.send(Message::Close(None)).await;
                            return (Ending::Retry, greeted);
                        }
                    }
                }
                () = tokio::time::sleep_until(deadline) => {
                    return (Ending::Lost("the server stopped answering".into()), greeted);
                }
            }
        }
    }

    /// Applies a command; messages it sends go to `out` (dropped offline).
    fn command(&mut self, command: Command, out: &mut Vec<Message>) -> Next {
        match command {
            Command::Token(token) => {
                if token.is_none() {
                    self.status(Status::SignedOut);
                }
                self.token = token;
                return Next::Reconnect;
            }
            Command::Attach { id, session, size, sink } => {
                self.attachments.insert(id, Attachment { session, size, channel: None, requested: false, sink });
            }
            Command::Detach(id) => {
                if let Some(channel) = self.attachments.remove(&id).and_then(|a| a.channel) {
                    self.channels.remove(&channel);
                    out.push(json(&ClientMessage::Detach { channel }));
                }
            }
            Command::Input(id, bytes) => {
                if let Some(channel) = self.attachments.get(&id).and_then(|a| a.channel) {
                    out.push(Message::Binary(frame(channel, &bytes).into()));
                }
            }
            Command::Resize(id, cols, rows) => {
                if let Some(attachment) = self.attachments.get_mut(&id) {
                    attachment.size = Some((cols, rows));
                    if let Some(channel) = attachment.channel {
                        out.push(json(&ClientMessage::Resize { channel, cols, rows }));
                    }
                }
            }
            Command::Send(message) => out.push(json(&message)),
        }
        Next::Continue
    }

    /// Handles a message from the server; `Err` ends the connection.
    fn receive(&mut self, message: ServerMessage, out: &mut Vec<Message>, greeted: &mut bool) -> Result<(), Ending> {
        match message {
            ServerMessage::Hello { protocol_version, user } => {
                if protocol_version != PROTOCOL_VERSION {
                    return Err(Ending::Mismatch(protocol_version));
                }
                *greeted = true;
                self.status(Status::Connected { user });
            }
            ServerMessage::Sessions { sessions } => {
                self.listed = Some(sessions.iter().map(|s| (s.id.clone(), (s.cols, s.rows))).collect());
                self.attach_listed(out, true);
                self.emit(Event::Message(Box::new(ServerMessage::Sessions { sessions })));
            }
            ServerMessage::SessionUpdated { session } => {
                if let Some(listed) = &mut self.listed {
                    listed.insert(session.id.clone(), (session.cols, session.rows));
                }
                // A session started a moment ago may be attached before it is listed.
                self.attach_listed(out, false);
                self.emit(Event::Message(Box::new(ServerMessage::SessionUpdated { session })));
            }
            ServerMessage::SessionRemoved { id } => {
                if let Some(listed) = &mut self.listed {
                    listed.remove(&id);
                }
                // Attached ones hear `detached`; those still waiting end here.
                let waiting: Vec<_> = self
                    .attachments
                    .iter()
                    .filter(|(_, a)| a.session == id && a.channel.is_none())
                    .map(|(id, _)| *id)
                    .collect();
                for attachment in waiting {
                    self.end(attachment);
                }
                self.emit(Event::Message(Box::new(ServerMessage::SessionRemoved { id })));
            }
            ServerMessage::Attached { channel, session, snapshot } => {
                let waiting = self
                    .attachments
                    .iter_mut()
                    .find(|(_, a)| a.requested && a.channel.is_none() && a.session == session.id);
                match waiting {
                    Some((id, attachment)) => {
                        attachment.channel = Some(channel);
                        attachment.requested = false;
                        attachment.sink.snapshot(&snapshot);
                        self.channels.insert(channel, *id);
                    }
                    // Detached while the attach was on its way.
                    None => out.push(json(&ClientMessage::Detach { channel })),
                }
            }
            ServerMessage::Snapshot { channel, snapshot } => {
                if let Some(attachment) = self.on_channel(channel) {
                    attachment.sink.snapshot(&snapshot);
                }
            }
            ServerMessage::Resized { channel, cols, rows } => {
                if let Some(attachment) = self.on_channel(channel) {
                    attachment.sink.resized(cols, rows);
                }
            }
            ServerMessage::Detached { channel } => {
                if let Some(id) = self.channels.remove(&channel) {
                    self.end(id);
                }
            }
            other => self.emit(Event::Message(Box::new(other))),
        }
        Ok(())
    }

    /// Sends `attach` for every attachment not attached on this connection
    /// whose session the server listed. With `end_unlisted` (the server just
    /// listed all its sessions) the others end; otherwise they wait for
    /// their session to be listed.
    fn attach_listed(&mut self, out: &mut Vec<Message>, end_unlisted: bool) {
        let Some(listed) = &self.listed else { return };
        let mut gone = Vec::new();
        for (id, attachment) in self.attachments.iter_mut().filter(|(_, a)| !a.requested && a.channel.is_none()) {
            match listed.get(&attachment.session) {
                Some(&own) => {
                    attachment.requested = true;
                    let (cols, rows) = attachment.size.unwrap_or(own);
                    out.push(json(&ClientMessage::Attach { session: attachment.session.clone(), cols, rows }));
                }
                None if end_unlisted => gone.push(*id),
                None => {}
            }
        }
        for id in gone {
            self.end(id);
        }
    }

    fn on_channel(&mut self, channel: u16) -> Option<&mut Attachment> {
        let id = self.channels.get(&channel)?;
        self.attachments.get_mut(id)
    }

    fn output(&mut self, bytes: &[u8]) {
        if let Some((channel, bytes)) = unframe(bytes)
            && let Some(attachment) = self.on_channel(channel)
        {
            attachment.sink.output(bytes);
        }
    }

    /// Ends an attachment the server let go of; its sink is dropped.
    fn end(&mut self, id: AttachmentId) {
        if let Some(attachment) = self.attachments.remove(&id) {
            self.emit(Event::Ended { attachment: id, session: attachment.session });
        }
    }

    /// Forgets the connection's channels: the next one attaches everything again.
    fn disconnected(&mut self) {
        self.listed = None;
        self.channels.clear();
        for attachment in self.attachments.values_mut() {
            attachment.channel = None;
            attachment.requested = false;
        }
    }

    fn status(&self, status: Status) {
        self.emit(Event::Status(status));
    }

    fn emit(&self, event: Event) {
        // Nobody listening any more is fine: the app is going away.
        let _ = self.events.unbounded_send(event);
    }
}

/// Opens the WebSocket; a refused token is [`Ending::Unauthorized`].
async fn connect(request: Request) -> Result<Socket, Ending> {
    let connector = Connector::Rustls(tls_config().map_err(|e| lost(&e))?);
    let connecting = tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(connector));
    match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
        Err(_) => Err(Ending::Lost("the server did not answer in time".into())),
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(tungstenite::Error::Http(response))) if response.status() == StatusCode::UNAUTHORIZED => {
            Err(Ending::Unauthorized)
        }
        Ok(Err(err)) => Err(lost(&err)),
    }
}

fn lost(err: &(dyn std::error::Error + 'static)) -> Ending {
    Ending::Lost(describe(err))
}

fn json(message: &ClientMessage) -> Message {
    // Client messages are plain data: they always serialize.
    Message::Text(serde_json::to_string(message).unwrap_or_default().into())
}

/// Why the server closed the socket.
fn closed(frame: Option<CloseFrame>) -> Ending {
    match frame {
        Some(frame) if u16::from(frame.code) == CLOSE_UNAUTHORIZED => Ending::Unauthorized,
        Some(frame) if !frame.reason.is_empty() => {
            Ending::Lost(format!("the server closed the connection: {}", frame.reason))
        }
        _ => Ending::Lost("the server closed the connection".into()),
    }
}

/// TLS for `wss://`: rustls with ring and the system's root certificates.
fn tls_config() -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for err in &native.errors {
        log::warn!("reading the system's certificates: {err}");
    }
    let (_added, _ignored) = roots.add_parsable_certificates(native.certs);
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_ten_seconds_with_jitter() {
        assert_eq!(backoff(0, 0.0), Duration::from_millis(250));
        assert_eq!(backoff(0, 1.0), Duration::from_millis(500));
        assert_eq!(backoff(1, 0.0), Duration::from_millis(500));
        assert_eq!(backoff(3, 1.0), Duration::from_secs(4));
        for attempt in [5, 20, u32::MAX] {
            assert_eq!(backoff(attempt, 0.0), Duration::from_secs(5));
            assert_eq!(backoff(attempt, 1.0), Duration::from_secs(10));
        }
    }

    #[test]
    fn tls_uses_ring_and_the_system_roots() {
        let config = tls_config().unwrap();
        assert!(Arc::ptr_eq(&config, &tls_config().unwrap()), "built once");
        assert!(config.crypto_provider().cipher_suites.iter().all(|s| s.suite() != rustls::CipherSuite::Unknown(0)));
    }

    #[test]
    fn closes_with_4001_mean_signed_out() {
        let frame = |code: u16, reason: &str| Some(CloseFrame { code: code.into(), reason: reason.to_owned().into() });
        assert!(matches!(closed(frame(4001, "signed out")), Ending::Unauthorized));
        assert!(matches!(closed(frame(1001, "going away")), Ending::Lost(why) if why.contains("going away")));
        assert!(matches!(closed(None), Ending::Lost(_)));
    }
}
