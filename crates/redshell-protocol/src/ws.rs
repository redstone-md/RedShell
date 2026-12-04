//! The WebSocket at `/api/ws`: one per client.
//!
//! Text frames carry JSON [`ClientMessage`]s and [`ServerMessage`]s, tagged
//! by `type`. Binary frames carry terminal bytes for an attached session:
//! a 2-byte big-endian channel number (from [`ServerMessage::Attached`])
//! followed by the bytes ([`frame`], [`unframe`]). From the server they are
//! program output, to be written to the client's terminal as they come;
//! from a client they are input, like [`ClientMessage::Input`] but for bytes
//! that are not UTF-8.
//!
//! The server's terminal answers the program's queries (device attributes,
//! cursor position, colours), so a client must not forward the replies its
//! own emulator generates while it draws the output.

use serde::{Deserialize, Serialize};

use crate::api::{ErrorCode, User};
use crate::session::{Approval, ApprovalDecision, ApprovalOutcome, SessionEvent, SessionInfo};

/// Messages a client sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Starts streaming a session. The client's terminal is `cols` × `rows`;
    /// the session takes that size once this client types into it. Answered
    /// by `attached`, then binary output frames.
    Attach {
        session: String,
        cols: u16,
        rows: u16,
    },
    Detach {
        channel: u16,
    },
    /// The client's terminal changed size.
    Resize {
        channel: u16,
        cols: u16,
        rows: u16,
    },
    /// Keys or pasted text for the program, as the terminal encodes them.
    Input {
        channel: u16,
        data: String,
    },
    Rename {
        session: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// Chooses what is pushed besides attached sessions: the session list
    /// (`sessions`, then `session_updated` / `session_removed`) and agent
    /// activity (`approvals`, then `approval_requested` / `approval_resolved`
    /// / `event`). Each call replaces the previous choice.
    Subscribe {
        sessions: bool,
        events: bool,
    },
    Approve {
        approval: String,
        decision: ApprovalDecision,
        #[serde(default)]
        message: Option<String>,
    },
}

/// Messages the server sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// First message on every connection.
    Hello {
        protocol_version: u32,
        user: User,
    },
    /// Reply to `attach`. Reset the terminal, size it to the snapshot and
    /// write `snapshot.data`; binary frames on `channel` follow.
    Attached {
        channel: u16,
        session: SessionInfo,
        snapshot: Snapshot,
    },
    /// The client fell behind and output was dropped: reset the terminal
    /// and redraw it from this snapshot, as after `attached`.
    Snapshot {
        channel: u16,
        snapshot: Snapshot,
    },
    /// The session's size changed (another client typed, or a resize).
    Resized {
        channel: u16,
        cols: u16,
        rows: u16,
    },
    /// The channel is closed: the session was killed, or on `detach`.
    Detached {
        channel: u16,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    SessionUpdated {
        session: SessionInfo,
    },
    SessionRemoved {
        id: String,
    },
    /// Approvals waiting when the client subscribed to events.
    Approvals {
        approvals: Vec<Approval>,
    },
    ApprovalRequested {
        approval: Approval,
    },
    ApprovalResolved {
        id: String,
        session: String,
        outcome: ApprovalOutcome,
        /// Who answered: a device's name, a browser's name (`Safari on
        /// iPhone`), or `terminal` when the agent went on after an answer in
        /// its own dialog. `null` when it timed out or the session ended.
        answered_by: Option<String>,
    },
    Event {
        event: SessionEvent,
    },
    /// A message could not be carried out.
    Error {
        code: ErrorCode,
        message: String,
    },
}

/// A session's screen for a client that joins: see `redshell-terminal`'s
/// replay. `data` redraws the scrollback and screen in a terminal reset to
/// `cols` × `rows`, and sets the modes listed in `modes` as it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Snapshot {
    pub cols: u16,
    pub rows: u16,
    pub data: String,
    pub modes: Modes,
}

/// Terminal modes a client needs to encode input and draw the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Modes {
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    /// Mouse events the program wants, `null` when it does not track it.
    pub mouse_tracking: Option<MouseTracking>,
    pub mouse_encoding: MouseEncoding,
    pub focus_reporting: bool,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShape,
    pub cursor_blinking: bool,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MouseTracking {
    /// DECSET 1000: presses and releases.
    Click,
    /// DECSET 1002: also motion with a button held.
    Drag,
    /// DECSET 1003: all motion.
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MouseEncoding {
    Normal,
    /// DECSET 1005.
    Utf8,
    /// DECSET 1006.
    Sgr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
    Hollow,
    Hidden,
}

/// A binary frame: `channel` as 2 big-endian bytes, then `bytes`.
pub fn frame(channel: u16, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.extend_from_slice(&channel.to_be_bytes());
    out.extend_from_slice(bytes);
    out
}

/// The channel and bytes of a binary frame; `None` when it is too short.
pub fn unframe(frame: &[u8]) -> Option<(u16, &[u8])> {
    let (channel, bytes) = frame.split_first_chunk::<2>()?;
    Some((u16::from_be_bytes(*channel), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = frame(0x0102, b"hi");
        assert_eq!(f, [1, 2, b'h', b'i']);
        assert_eq!(unframe(&f), Some((0x0102, &b"hi"[..])));
        assert_eq!(unframe(&[7]), None);
        assert_eq!(unframe(&[0, 7]), Some((7, &b""[..])));
    }

    #[test]
    fn messages_are_tagged_snake_case() {
        let msg: ClientMessage =
            serde_json::from_str(r#"{"type":"attach","session":"s1","cols":80,"rows":24}"#).unwrap();
        assert_eq!(msg, ClientMessage::Attach { session: "s1".into(), cols: 80, rows: 24 });
        let approve = r#"{"type":"approve","approval":"a","decision":"terminal","message":null}"#;
        assert!(matches!(
            serde_json::from_str(approve).unwrap(),
            ClientMessage::Approve { decision: ApprovalDecision::Terminal, .. }
        ));
        let out = serde_json::to_string(&ServerMessage::Detached { channel: 3 }).unwrap();
        assert_eq!(out, r#"{"type":"detached","channel":3}"#);
    }
}
