//! Sessions, the profiles they start from, agent state, approvals and events.

use serde::{Deserialize, Serialize};

/// What a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Shell,
    /// A coding agent (Claude Code, Codex, …): see [`SessionInfo::agent`].
    Agent,
    Ssh,
    /// A custom command line.
    Command,
}

/// Something a session can be started from (`GET /api/profiles`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Profile {
    /// `shell`, `agent:<id>` or `ssh:<host name>`.
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    pub description: String,
    /// `false` when the program is not installed on the server.
    pub available: bool,
    /// For SSH hosts: the folder they are listed under.
    pub group: Option<String>,
}

/// `POST /api/sessions`. Starts `profile` (the default shell when absent),
/// or `command` when given; `cwd` is the folder it starts in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct CreateSessionRequest {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub profile: Option<String>,
    /// Program and arguments, run without a shell.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub cwd: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    /// Initial size; 100 × 30 when absent.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub cols: Option<u16>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub rows: Option<u16>,
}

/// `PATCH /api/sessions/{id}`: a name, or `null` to go back to the title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RenameSessionRequest {
    pub name: Option<String>,
}

/// Where an agent is in its turn, from its hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// Started, nothing asked yet.
    Idle,
    Working,
    /// Waiting for an [`Approval`].
    NeedsApproval,
    /// Waiting for the user to type (a question, an idle prompt).
    NeedsInput,
    /// The turn ended; [`SessionInfo::last_message`] has its last words.
    Finished,
}

/// How a session's program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ExitState {
    /// Exit code; `null` when the OS could not tell.
    pub code: Option<i32>,
    pub at: i64,
}

/// A session on the server (`GET /api/sessions`, `sessions` messages).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SessionInfo {
    pub id: String,
    /// The name a user gave it.
    pub name: Option<String>,
    /// The program's title, else the profile's name.
    pub title: String,
    pub kind: SessionKind,
    /// The profile it started from (`shell`, `agent:claude`, `ssh:prod`),
    /// absent for a custom command.
    pub profile: Option<String>,
    /// That profile's name (`Claude Code`, `prod`).
    pub profile_name: Option<String>,
    /// The custom command it runs, when it was started from one.
    pub command: Option<Vec<String>>,
    /// The folder it was started in: with `profile` or `command`, enough to
    /// start it again.
    pub start_cwd: Option<String>,
    /// Agent id (`claude`, `codex`, …) for agent sessions.
    pub agent: Option<String>,
    pub agent_state: Option<AgentState>,
    /// The agent's last message when its turn finished.
    pub last_message: Option<String>,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub created_at: i64,
    /// Last output or input.
    pub active_at: i64,
    /// The last line of text on screen.
    pub last_line: Option<String>,
    /// Set once the program exited. The session stays, with its final
    /// screen, until it is killed.
    pub exit: Option<ExitState>,
    /// Approvals waiting for an answer.
    pub pending_approvals: u32,
}

/// A permission request an agent holds open until a client answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Approval {
    pub id: String,
    pub session: String,
    /// Tool name, as the agent reports it (`Bash`, `Edit`, `WebFetch`, …).
    pub tool: String,
    /// The tool's input as the agent sent it (for `Bash`: `command`,
    /// `description`; for `Edit`: `file_path`, `old_string`, `new_string`).
    pub input: serde_json::Value,
    /// One line for lists and notifications: the command, the file, the URL.
    pub summary: String,
    /// What the agent says the call does (`tool_input.description`).
    pub description: Option<String>,
    /// Permission rules the agent suggests (Claude Code's
    /// `permission_suggestions`); `allow_always` applies them. Absent when
    /// there are none, and then "always" is not offered.
    pub permission_suggestions: Option<serde_json::Value>,
    pub created_at: i64,
    /// After this the agent asks in its own terminal.
    pub expires_at: i64,
}

/// `POST /api/approvals/{id}` and the `approve` message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ApprovalAnswer {
    pub decision: ApprovalDecision,
    /// With `deny`: told to the agent as the reason.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Allow,
    /// Allow, and apply the approval's `permission_suggestions` so the agent
    /// does not ask again.
    AllowAlways,
    Deny,
    /// No decision: the agent shows its own dialog in the terminal.
    Terminal,
}

/// How an approval ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Allowed,
    Denied,
    /// Left to the agent's own dialog: a client chose to answer in the
    /// terminal, or the agent moved on because it was answered there.
    Terminal,
    TimedOut,
    /// The session ended or was killed.
    Gone,
}

/// Something a session wants the user to notice (`event` messages).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SessionEvent {
    pub session: String,
    pub kind: EventKind,
    pub title: Option<String>,
    pub body: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// An agent asks for permission; an `approval_requested` message has it.
    ApprovalRequested,
    /// An agent waits for the user to type.
    NeedsInput,
    /// An agent finished its turn; `body` is its last message.
    Finished,
    /// The program asked for a desktop notification (OSC 9 / OSC 777).
    Notification,
    /// The program rang the bell.
    Bell,
    /// The program exited; `body` is the exit code.
    Exited,
}
