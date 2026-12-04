//! One server-owned terminal session.
//!
//! The session owns a [`Terminal`] (PTY + VT state) that keeps running
//! whoever is connected. Output reaches clients through the [`OutputHub`],
//! tagged with its byte offset so a client that joins gets a snapshot and
//! then exactly the output after it. A small thread per session drains the
//! terminal's events and writes input, so a program that stops reading its
//! input never blocks an async worker.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use parking_lot::Mutex;
use redshell_core::SessionObserver;
use redshell_protocol::{AgentState, ApprovalOutcome, EventKind, ExitState, SessionInfo, SessionKind};
use redshell_terminal::{GridSize, Replay, Terminal, TerminalEvent, TerminalOptions};

use super::Ctx;
use super::launch::Launch;
use super::output::{Feed, OutputHub};
use crate::bus::BusEvent;
use crate::{now_ms, truncate};

/// Lines of history a joining client gets.
pub const REPLAY_SCROLLBACK: usize = 2_000;
/// Session list updates for output are sent at most this often.
const ACTIVITY_DEBOUNCE: Duration = Duration::from_secs(1);
/// Bells closer together than this raise one event.
const BELL_QUIET: Duration = Duration::from_secs(2);
/// Input chunks waiting for a program that does not read.
const INPUT_QUEUE: usize = 1024;
/// Input bytes waiting for a program that does not read; more is refused.
const MAX_QUEUED_INPUT: usize = 4 << 20;
/// Longest session name.
const MAX_NAME: usize = 100;

/// A session name as given, trimmed; empty means none. Refused past
/// [`MAX_NAME`] characters or with control characters.
pub fn session_name(name: Option<String>) -> Result<Option<String>, String> {
    let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
    match name {
        Some(n) if n.chars().count() > MAX_NAME || n.chars().any(char::is_control) => {
            Err(format!("a session name has at most {MAX_NAME} characters and no control characters"))
        }
        name => Ok(name),
    }
}

/// A session's hook credentials and the files that carry them.
pub struct AgentHook {
    pub token: String,
    pub files: Vec<PathBuf>,
}

#[derive(Default)]
struct State {
    name: Option<String>,
    title: Option<String>,
    cwd: Option<String>,
    agent_state: Option<AgentState>,
    last_message: Option<String>,
    exit: Option<ExitState>,
    /// The client whose size the session has: the one that typed last.
    size_owner: Option<u64>,
}

/// When output last came, and whether a list update for it is scheduled.
struct Activity {
    at: AtomicI64,
    flush_pending: Arc<AtomicBool>,
}

impl Activity {
    /// Sends a session list update in a moment, unless one is on its way.
    fn schedule_update(&self, ctx: &Ctx, session: &str) {
        if !self.flush_pending.swap(true, Ordering::AcqRel) {
            let (pending, bus, id) = (self.flush_pending.clone(), ctx.bus.clone(), session.to_owned());
            ctx.runtime.spawn(async move {
                tokio::time::sleep(ACTIVITY_DEBOUNCE).await;
                pending.store(false, Ordering::Release);
                bus.send(BusEvent::SessionChanged(id));
            });
        }
    }
}

pub struct Session {
    pub id: String,
    pub launch: Launch,
    pub created_at: i64,
    terminal: Terminal,
    hub: Arc<OutputHub>,
    activity: Arc<Activity>,
    input: Sender<Vec<u8>>,
    /// Bytes in `input`, bounded by [`MAX_QUEUED_INPUT`].
    queued_input: AtomicUsize,
    state: Mutex<State>,
    /// When each user last typed here, so they are not pushed about it.
    typists: Mutex<HashMap<i64, Instant>>,
    hook: Option<AgentHook>,
    ctx: Arc<Ctx>,
}

impl Session {
    /// Starts `launch` in a PTY of `cols` × `rows`, kept within what
    /// [`clamp_size`] allows.
    pub fn spawn(
        id: String,
        launch: Launch,
        hook: Option<AgentHook>,
        (cols, rows): (u16, u16),
        ctx: Arc<Ctx>,
    ) -> anyhow::Result<Arc<Self>> {
        let hub = Arc::new(OutputHub::new());
        let terminal_settings = ctx.settings.get().terminal;
        let now = now_ms();
        let activity = Arc::new(Activity { at: AtomicI64::new(now), flush_pending: Arc::new(AtomicBool::new(false)) });
        let tap = Tap {
            session: id.clone(),
            hub: hub.clone(),
            activity: activity.clone(),
            ctx: ctx.clone(),
            offset: 0,
            last_bell: None,
        };
        let terminal = Terminal::spawn(
            &launch.spec,
            TerminalOptions {
                size: grid(clamp_size(cols, rows)),
                scrollback: terminal_settings.scrollback_lines,
                term_env: terminal_settings.term,
                observer: Some(Box::new(tap)),
                ..Default::default()
            },
        )
        .inspect_err(|_| {
            for file in hook.iter().flat_map(|h| &h.files) {
                let _ = std::fs::remove_file(file);
            }
        })?;
        let (input, input_rx) = crossbeam_channel::bounded(INPUT_QUEUE);
        let events = terminal.events().clone();
        let agent_state = (launch.kind == SessionKind::Agent).then_some(AgentState::Idle);
        let session = Arc::new(Self {
            id,
            launch,
            created_at: now,
            terminal,
            hub,
            activity,
            input,
            queued_input: AtomicUsize::new(0),
            state: Mutex::new(State { agent_state, ..Default::default() }),
            typists: Mutex::new(HashMap::new()),
            hook,
            ctx,
        });
        let weak = Arc::downgrade(&session);
        std::thread::Builder::new().name("redshell-session".into()).spawn(move || pump(weak, events, input_rx))?;
        Ok(session)
    }

    pub fn info(&self) -> SessionInfo {
        let state = self.state.lock();
        let size = self.terminal.size();
        let launch = &self.launch;
        SessionInfo {
            id: self.id.clone(),
            name: state.name.clone(),
            title: state.title.clone().unwrap_or_else(|| launch.title.clone()),
            kind: launch.kind,
            profile: launch.profile.clone(),
            profile_name: launch.profile_name.clone(),
            command: launch.command.clone(),
            start_cwd: launch.start_cwd.clone(),
            agent: launch.agent.clone(),
            agent_state: state.agent_state,
            last_message: state.last_message.clone(),
            cwd: state.cwd.clone().or_else(|| launch.start_cwd.clone()),
            cols: size.cols,
            rows: size.rows,
            created_at: self.created_at,
            active_at: self.activity.at.load(Ordering::Relaxed),
            last_line: self.terminal.last_line().map(|l| truncate(l.trim_end(), 200)),
            exit: state.exit,
            pending_approvals: self.ctx.approvals.count(&self.id),
        }
    }

    /// A queue of output from now on; see [`OutputHub::subscribe`].
    pub fn subscribe(&self) -> tokio::sync::mpsc::Receiver<Feed> {
        self.hub.subscribe()
    }

    /// The screen for a joining client. Takes the terminal lock: call it
    /// off the async workers.
    pub fn replay(&self) -> Replay {
        self.terminal.replay(REPLAY_SCROLLBACK)
    }

    /// A client attached at its size; the first one sizes the session.
    pub fn attached(&self, client: u64, cols: u16, rows: u16) {
        let first = {
            let mut state = self.state.lock();
            let first = state.size_owner.is_none();
            if first {
                state.size_owner = Some(client);
            }
            first
        };
        if first {
            self.resize(cols, rows);
        }
    }

    /// A client's terminal changed size: the session follows if that client
    /// owns its size.
    pub fn client_resized(&self, client: u64, cols: u16, rows: u16) {
        if self.state.lock().size_owner == Some(client) {
            self.resize(cols, rows);
        }
    }

    /// A client detached: it no longer owns the size.
    pub fn detached(&self, client: u64) {
        let mut state = self.state.lock();
        if state.size_owner == Some(client) {
            state.size_owner = None;
        }
    }

    /// Input from a client of `user`, which takes over the size (tmux's
    /// `window-size latest`). `false` when the program is not keeping up:
    /// the input is dropped once [`MAX_QUEUED_INPUT`] bytes wait.
    pub fn input(&self, client: u64, user: i64, (cols, rows): (u16, u16), bytes: Vec<u8>) -> bool {
        self.typists.lock().insert(user, Instant::now());
        let submits = bytes.contains(&b'\r');
        {
            let mut state = self.state.lock();
            state.size_owner = Some(client);
            if state.exit.is_some() {
                return true;
            }
        }
        self.resize(cols, rows);
        self.activity.at.store(now_ms(), Ordering::Relaxed);
        if submits && self.launch.agent.as_deref() != Some("claude") {
            // Agents without a prompt hook (Codex) go back to work when the user sends a line;
            // Claude Code says so itself (UserPromptSubmit).
            self.update_agent(|state, _| {
                matches!(state, Some(AgentState::Finished | AgentState::NeedsInput | AgentState::Idle))
                    .then_some((AgentState::Working, None))
            });
        }
        let len = bytes.len();
        if self.queued_input.fetch_add(len, Ordering::AcqRel) + len > MAX_QUEUED_INPUT {
            self.queued_input.fetch_sub(len, Ordering::AcqRel);
            return false;
        }
        match self.input.try_send(bytes) {
            Ok(()) => true,
            Err(err) => {
                self.queued_input.fetch_sub(len, Ordering::AcqRel);
                matches!(err, TrySendError::Disconnected(_))
            }
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_size(cols, rows);
        let size = self.terminal.size();
        if (size.cols, size.rows) == (cols, rows) {
            return;
        }
        self.terminal.resize(grid((cols, rows)));
        self.hub.publish(Feed::Resized { cols, rows });
        self.changed();
    }

    /// Names the session; `name` went through [`session_name`].
    pub fn rename(&self, name: Option<String>) {
        self.state.lock().name = name;
        self.changed();
    }

    /// Changes the agent state when `next` says so, given the current one.
    /// `next` returns the new state and, for `Finished`, the last message.
    pub fn update_agent(
        &self,
        next: impl FnOnce(Option<AgentState>, &Option<String>) -> Option<(AgentState, Option<String>)>,
    ) {
        let changed = {
            let mut state = self.state.lock();
            match next(state.agent_state, &state.last_message) {
                Some((agent_state, message)) if state.agent_state != Some(agent_state) || message.is_some() => {
                    state.agent_state = Some(agent_state);
                    if let Some(message) = message {
                        state.last_message = Some(truncate(&message, 4000));
                    }
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.changed();
        }
    }

    /// Whether `user` typed here within `within`.
    pub fn typed_recently(&self, user: i64, within: Duration) -> bool {
        self.typists.lock().get(&user).is_some_and(|at| at.elapsed() < within)
    }

    /// Whether `token` is this session's hook token.
    pub fn hook_token_matches(&self, token: &str) -> bool {
        self.hook.as_ref().is_some_and(|h| crate::auth::secret::same_secret(&h.token, token))
    }

    pub fn is_exited(&self) -> bool {
        self.state.lock().exit.is_some()
    }

    /// Ends the program and every client's stream.
    pub fn kill(&self) {
        self.terminal.kill();
        self.hub.close();
        self.release();
    }

    /// Lets go of what only a running program needs.
    fn release(&self) {
        self.ctx.approvals.settle_session(&self.id, ApprovalOutcome::Gone, None);
        for file in self.hook.iter().flat_map(|h| &h.files) {
            let _ = std::fs::remove_file(file);
        }
    }

    pub fn changed(&self) {
        self.ctx.bus.send(BusEvent::SessionChanged(self.id.clone()));
    }

    fn on_event(&self, event: TerminalEvent) {
        match event {
            TerminalEvent::Wakeup => self.terminal.ack_wakeup(),
            // Agents animate their titles: list updates for them are debounced like output.
            TerminalEvent::Title(title) => {
                self.state.lock().title = Some(truncate(&title, 200));
                self.activity.schedule_update(&self.ctx, &self.id);
            }
            TerminalEvent::ResetTitle => {
                self.state.lock().title = None;
                self.activity.schedule_update(&self.ctx, &self.id);
            }
            TerminalEvent::Cwd(cwd) => {
                self.state.lock().cwd = Some(cwd);
                self.changed();
            }
            TerminalEvent::Exited(code) => {
                self.state.lock().exit = Some(ExitState { code, at: now_ms() });
                self.release();
                if let Err(err) = self.ctx.store.record_session_end(&self.id, code) {
                    log::error!("recording the end of session {}: {err:#}", self.id);
                }
                let body = code.map_or_else(|| "unknown".to_owned(), |c| c.to_string());
                self.ctx.event(&self.id, EventKind::Exited, None, Some(body));
                self.changed();
            }
            TerminalEvent::Bell | TerminalEvent::ClipboardStore(_) | TerminalEvent::CommandFinished(_) => {}
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.release();
    }
}

/// A client's size as a session takes it: 2 to 1000 columns, 1 to 500
/// rows. A terminal of 0 × 0 cannot exist, and a huge one would take
/// gigabytes.
fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(2, 1000), rows.clamp(1, 500))
}

fn grid((cols, rows): (u16, u16)) -> GridSize {
    GridSize { cols, rows, ..GridSize::default() }
}

/// Drains the terminal's events and writes input, until the session is gone.
fn pump(session: Weak<Session>, events: Receiver<TerminalEvent>, input: Receiver<Vec<u8>>) {
    loop {
        crossbeam_channel::select! {
            recv(events) -> event => {
                let (Ok(event), Some(session)) = (event, session.upgrade()) else { break };
                session.on_event(event);
            }
            recv(input) -> bytes => {
                let (Ok(bytes), Some(session)) = (bytes, session.upgrade()) else { break };
                session.terminal.write(&bytes);
                session.queued_input.fetch_sub(bytes.len(), Ordering::AcqRel);
            }
        }
    }
}

/// The session's observer, on the PTY reader thread: output to the hub,
/// bells and notifications to the bus. Never blocks.
struct Tap {
    session: String,
    hub: Arc<OutputHub>,
    activity: Arc<Activity>,
    ctx: Arc<Ctx>,
    /// Output bytes so far; matches the terminal's count after each chunk.
    offset: u64,
    last_bell: Option<Instant>,
}

impl SessionObserver for Tap {
    fn on_output(&mut self, bytes: &[u8]) {
        self.offset += bytes.len() as u64;
        self.hub.publish(Feed::Output { end: self.offset, bytes: Arc::from(bytes) });
        self.activity.at.store(now_ms(), Ordering::Relaxed);
        self.activity.schedule_update(&self.ctx, &self.session);
    }

    fn on_bell(&mut self) {
        let now = Instant::now();
        if self.last_bell.is_none_or(|last| now.duration_since(last) >= BELL_QUIET) {
            self.last_bell = Some(now);
            self.ctx.event(&self.session, EventKind::Bell, None, None);
        }
    }

    fn on_alt_screen(&mut self, active: bool) {
        if !active {
            self.hub.publish(Feed::LeftAltScreen);
        }
    }

    fn on_notification(&mut self, title: Option<&str>, body: &str) {
        self.ctx.event(
            &self.session,
            EventKind::Notification,
            title.map(|t| truncate(t, 200)),
            Some(truncate(body, 1000)),
        );
    }
}
