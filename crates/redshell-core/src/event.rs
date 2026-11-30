//! Lifecycle events broadcast to plugins.

use serde::{Deserialize, Serialize};

use crate::SessionId;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AppEvent {
    Started {
        version: String,
    },
    SessionStarted {
        session: SessionId,
        profile: String,
        title: String,
    },
    SessionTitleChanged {
        session: SessionId,
        title: String,
    },
    /// A command line the user submitted (best effort, from typed input).
    CommandSubmitted {
        session: SessionId,
        command: String,
    },
    SessionExited {
        session: SessionId,
        exit_code: Option<i32>,
    },
    ThemeChanged {
        theme: String,
    },
    Quitting,
}
