//! `/api/ws`: one WebSocket per client, multiplexing attached sessions.
//!
//! The connection task reads client messages and server-wide events; one
//! writer task owns the socket; each attached session has a forwarder task
//! that turns its output queue into binary frames. A forwarder whose queue
//! ended because the client fell behind sends a fresh snapshot and goes on;
//! one whose session is gone sends `detached`. A client whose snapshot was
//! taken on the alternate screen has nothing behind it, so it gets a fresh
//! snapshot as well when the program leaves that screen.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Extension;
use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures_util::{SinkExt as _, StreamExt as _};
use redshell_protocol::{
    ApprovalAnswer, ClientMessage, ErrorCode, Modes, MouseEncoding as WireEncoding, MouseTracking as WireTracking,
    PROTOCOL_VERSION, ServerMessage, Snapshot, frame, unframe,
};
use redshell_terminal::{CursorShape, MouseEncoding, MouseTracking, Replay};
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;

use super::Shared;
use super::error::Failure;
use super::sessions::answer_approval;
use crate::auth::{Client, Principal};
use crate::bus::BusEvent;
use crate::sessions::{Feed, Session, session_name};

/// Largest message a client may send.
const MAX_MESSAGE: usize = 1 << 20;
/// Messages waiting for the socket.
const OUTBOX: usize = 32;
/// Pings find connections a phone dropped without closing.
const PING_EVERY: Duration = Duration::from_secs(30);

/// Ids of attachments across connections, for "the client that typed last".
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    client: Client,
) -> Response {
    ws.max_message_size(MAX_MESSAGE).on_upgrade(move |socket| Connection::run(app, principal, client, socket))
}

struct Attachment {
    session: Arc<Session>,
    client: u64,
    size: (u16, u16),
    forwarder: AbortHandle,
}

struct Connection {
    app: Shared,
    principal: Principal,
    client: Client,
    out: mpsc::Sender<Message>,
    channels: HashMap<u16, Attachment>,
    next_channel: u16,
    sessions: bool,
    events: bool,
}

impl Connection {
    async fn run(app: Shared, principal: Principal, client: Client, socket: WebSocket) {
        let (mut sink, mut stream) = socket.split();
        let (out, mut outbox) = mpsc::channel::<Message>(OUTBOX);
        let writer = tokio::spawn(async move {
            while let Some(message) = outbox.recv().await {
                let close = matches!(message, Message::Close(_));
                if sink.send(message).await.is_err() || close {
                    break;
                }
            }
        });
        let mut bus = app.bus.subscribe();
        let mut this = Self {
            app,
            principal,
            client,
            out,
            channels: HashMap::new(),
            next_channel: 1,
            sessions: false,
            events: false,
        };
        this.send(&ServerMessage::Hello { protocol_version: PROTOCOL_VERSION, user: this.principal.user.clone() })
            .await;
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
        loop {
            tokio::select! {
                message = stream.next() => match message {
                    Some(Ok(Message::Text(text))) => this.on_text(&text).await,
                    Some(Ok(Message::Binary(bytes))) => this.on_binary(&bytes).await,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                },
                event = bus.recv() => match event {
                    Ok(event) => if !this.on_bus(event).await { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => this.resend_views().await,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                _ = ping.tick() => {
                    // Also catches sign-outs from elsewhere: the `user` CLI, an expired cookie.
                    if !this.still_signed_in() {
                        this.close().await;
                        break;
                    }
                    this.app.auth.seen(&mut this.principal, &this.client);
                    let _ = this.out.send(Message::Ping(Default::default())).await;
                }
            }
        }
        for (_, attachment) in this.channels.drain() {
            attachment.forwarder.abort();
            attachment.session.detached(attachment.client);
        }
        drop(this);
        let _ = writer.await;
    }

    async fn send(&self, message: &ServerMessage) {
        send(&self.out, message).await;
    }

    async fn fail(&self, failure: Failure) {
        self.send(&ServerMessage::Error { code: failure.0.code, message: failure.0.message }).await;
    }

    async fn on_text(&mut self, text: &str) {
        match serde_json::from_str::<ClientMessage>(text) {
            Ok(message) => {
                if let Err(failure) = self.on_message(message).await {
                    self.fail(failure).await;
                }
            }
            Err(err) => self.fail(Failure::bad_request(format!("unreadable message: {err}"))).await,
        }
    }

    async fn on_binary(&mut self, bytes: &[u8]) {
        let result = match unframe(bytes) {
            Some((channel, data)) => self.input(channel, data.to_vec()),
            None => Err(Failure::bad_request("a binary frame starts with a 2-byte channel")),
        };
        if let Err(failure) = result {
            self.fail(failure).await;
        }
    }

    async fn on_message(&mut self, message: ClientMessage) -> Result<(), Failure> {
        match message {
            ClientMessage::Attach { session, cols, rows } => self.attach(&session, cols, rows).await?,
            ClientMessage::Detach { channel } => {
                let attachment = self.channels.remove(&channel).ok_or_else(|| Failure::not_found("channel"))?;
                attachment.forwarder.abort();
                attachment.session.detached(attachment.client);
                self.send(&ServerMessage::Detached { channel }).await;
            }
            ClientMessage::Resize { channel, cols, rows } => {
                let attachment = self.channels.get_mut(&channel).ok_or_else(|| Failure::not_found("channel"))?;
                attachment.size = (cols, rows);
                attachment.session.client_resized(attachment.client, cols, rows);
            }
            ClientMessage::Input { channel, data } => self.input(channel, data.into_bytes())?,
            ClientMessage::Rename { session, name } => {
                let name = session_name(name).map_err(Failure::bad_request)?;
                self.app.sessions.get(&session).ok_or_else(|| Failure::not_found("session"))?.rename(name);
            }
            ClientMessage::Subscribe { sessions, events } => {
                (self.sessions, self.events) = (sessions, events);
                self.resend_views().await;
            }
            ClientMessage::Approve { approval, decision, message } => {
                answer_approval(
                    &self.app,
                    &self.principal,
                    &self.client,
                    &approval,
                    ApprovalAnswer { decision, message },
                )?;
            }
        }
        Ok(())
    }

    fn input(&self, channel: u16, bytes: Vec<u8>) -> Result<(), Failure> {
        let attachment = self.channels.get(&channel).ok_or_else(|| Failure::not_found("channel"))?;
        if attachment.session.input(attachment.client, self.principal.user.id, attachment.size, bytes) {
            Ok(())
        } else {
            Err(Failure::new(ErrorCode::Conflict, "input dropped: the program is not reading it"))
        }
    }

    async fn attach(&mut self, id: &str, cols: u16, rows: u16) -> Result<(), Failure> {
        let session = self.app.sessions.get(id).ok_or_else(|| Failure::not_found("session"))?;
        let channel = (0..u16::MAX)
            .map(|i| self.next_channel.wrapping_add(i).max(1))
            .find(|c| !self.channels.contains_key(c))
            .ok_or_else(|| Failure::bad_request("too many attached sessions"))?;
        self.next_channel = channel.wrapping_add(1);
        let client = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
        session.attached(client, cols, rows);
        let (queue, replay) = subscribe(&session).await?;
        let attached = ServerMessage::Attached { channel, session: session.info(), snapshot: snapshot(&replay) };
        self.send(&attached).await;
        let forwarder =
            tokio::spawn(forward(self.app.clone(), session.clone(), channel, self.out.clone(), queue, replay));
        self.channels
            .insert(channel, Attachment { session, client, size: (cols, rows), forwarder: forwarder.abort_handle() });
        Ok(())
    }

    /// Handles a server-wide event; `false` closes the connection.
    async fn on_bus(&mut self, event: BusEvent) -> bool {
        let mine = self.principal.credential;
        match event {
            BusEvent::Revoked(credential) if credential == mine => return self.close().await,
            BusEvent::RevokedAllBut { user_id, keep } if user_id == self.principal.user.id && keep != mine => {
                return self.close().await;
            }
            BusEvent::SessionChanged(id) if self.sessions => {
                if let Some(session) = self.app.sessions.get(&id) {
                    self.send(&ServerMessage::SessionUpdated { session: session.info() }).await;
                }
            }
            BusEvent::SessionRemoved(id) if self.sessions => self.send(&ServerMessage::SessionRemoved { id }).await,
            BusEvent::ApprovalRequested(approval) if self.events => {
                self.send(&ServerMessage::ApprovalRequested { approval }).await;
            }
            BusEvent::ApprovalResolved { id, session, outcome, answered_by } if self.events => {
                self.send(&ServerMessage::ApprovalResolved { id, session, outcome, answered_by }).await;
            }
            BusEvent::Event(event) if self.events => self.send(&ServerMessage::Event { event }).await,
            _ => {}
        }
        true
    }

    /// Sends the full session list and pending approvals the client chose.
    async fn resend_views(&self) {
        if self.sessions {
            self.send(&ServerMessage::Sessions { sessions: self.app.sessions.list() }).await;
        }
        if self.events {
            self.send(&ServerMessage::Approvals { approvals: self.app.sessions.ctx().approvals.pending() }).await;
        }
    }

    fn still_signed_in(&self) -> bool {
        self.principal.still_valid(&self.app.store).unwrap_or_else(|err| {
            log::error!("checking a sign-in: {err:#}");
            true
        })
    }

    async fn close(&self) -> bool {
        let frame = CloseFrame { code: 4001, reason: "signed out".into() };
        let _ = self.out.send(Message::Close(Some(frame))).await;
        false
    }
}

async fn send(out: &mpsc::Sender<Message>, message: &ServerMessage) -> bool {
    match serde_json::to_string(message) {
        Ok(text) => out.send(Message::Text(text.into())).await.is_ok(),
        Err(err) => {
            log::error!("encoding a message: {err}");
            true
        }
    }
}

/// Output from now on, and the screen up to where it starts.
async fn subscribe(session: &Arc<Session>) -> Result<(mpsc::Receiver<Feed>, Replay), Failure> {
    let queue = session.subscribe();
    let s = session.clone();
    let replay = tokio::task::spawn_blocking(move || s.replay()).await.map_err(anyhow::Error::from)?;
    Ok((queue, replay))
}

/// Streams a session's output to one channel; see the module docs.
async fn forward(
    app: Shared,
    session: Arc<Session>,
    channel: u16,
    out: mpsc::Sender<Message>,
    mut queue: mpsc::Receiver<Feed>,
    replay: Replay,
) {
    let mut offset = replay.offset;
    // The client's screen came from the alternate screen.
    let mut on_alt = replay.modes.alt_screen;
    loop {
        while let Some(feed) = queue.recv().await {
            let sent = match feed {
                Feed::Output { end, bytes } => {
                    if end <= offset {
                        continue;
                    }
                    let skip = offset.saturating_sub(end - bytes.len() as u64) as usize;
                    offset = end;
                    out.send(Message::Binary(frame(channel, &bytes[skip..]).into())).await.is_ok()
                }
                Feed::Resized { cols, rows } => send(&out, &ServerMessage::Resized { channel, cols, rows }).await,
                Feed::LeftAltScreen if on_alt => break,
                Feed::LeftAltScreen => continue,
            };
            if !sent {
                return;
            }
        }
        if app.sessions.get(&session.id).is_none() {
            send(&out, &ServerMessage::Detached { channel }).await;
            return;
        }
        // The client fell behind, or lacks the screen the program went back to: start over.
        let Ok((fresh, replay)) = subscribe(&session).await else { return };
        (queue, offset, on_alt) = (fresh, replay.offset, replay.modes.alt_screen);
        if !send(&out, &ServerMessage::Snapshot { channel, snapshot: snapshot(&replay) }).await {
            return;
        }
    }
}

/// The wire form of a terminal replay.
fn snapshot(replay: &Replay) -> Snapshot {
    let m = &replay.modes;
    Snapshot {
        cols: replay.cols,
        rows: replay.rows,
        data: replay.data.clone(),
        modes: Modes {
            alt_screen: m.alt_screen,
            app_cursor: m.app_cursor,
            app_keypad: m.app_keypad,
            bracketed_paste: m.bracketed_paste,
            mouse_tracking: m.mouse.map(|p| match p.tracking {
                MouseTracking::Click => WireTracking::Click,
                MouseTracking::Drag => WireTracking::Drag,
                MouseTracking::Motion => WireTracking::Motion,
            }),
            mouse_encoding: match m.mouse.map(|p| p.encoding) {
                Some(MouseEncoding::Sgr) => WireEncoding::Sgr,
                Some(MouseEncoding::Utf8) => WireEncoding::Utf8,
                Some(MouseEncoding::Normal) | None => WireEncoding::Normal,
            },
            focus_reporting: m.focus_reporting,
            cursor_visible: m.cursor_visible,
            cursor_shape: match m.cursor_shape {
                CursorShape::Block => redshell_protocol::CursorShape::Block,
                CursorShape::Bar => redshell_protocol::CursorShape::Bar,
                CursorShape::Underline => redshell_protocol::CursorShape::Underline,
                CursorShape::Hollow => redshell_protocol::CursorShape::Hollow,
                CursorShape::Hidden => redshell_protocol::CursorShape::Hidden,
            },
            cursor_blinking: m.cursor_blinking,
            title: m.title.clone(),
        },
    }
}
