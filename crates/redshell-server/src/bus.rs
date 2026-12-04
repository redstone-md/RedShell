//! Server-wide notifications, fanned out to every WebSocket.
//!
//! Senders never wait: a connection that falls behind gets `Lagged` and
//! resends its full view (the session list, the pending approvals).

use redshell_protocol::{Approval, ApprovalOutcome, SessionEvent};
use tokio::sync::broadcast;

use crate::store::Credential;

#[derive(Debug, Clone)]
pub enum BusEvent {
    /// Something in the session's [`redshell_protocol::SessionInfo`] changed.
    SessionChanged(String),
    SessionRemoved(String),
    ApprovalRequested(Approval),
    ApprovalResolved {
        id: String,
        session: String,
        outcome: ApprovalOutcome,
        answered_by: Option<String>,
    },
    Event(SessionEvent),
    /// A credential was revoked: its WebSockets close.
    Revoked(Credential),
    /// Every credential of the user except `keep` was revoked.
    RevokedAllBut {
        user_id: i64,
        keep: Credential,
    },
}

#[derive(Clone)]
pub struct Bus(broadcast::Sender<BusEvent>);

impl Default for Bus {
    fn default() -> Self {
        Self(broadcast::channel(1024).0)
    }
}

impl Bus {
    pub fn send(&self, event: BusEvent) {
        // No receivers (no client connected) is fine.
        let _ = self.0.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BusEvent> {
        self.0.subscribe()
    }
}
