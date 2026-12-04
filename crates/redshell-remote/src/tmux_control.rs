//! tmux control mode (`tmux -C`), the protocol iTerm2 uses for its native
//! tmux integration.
//!
//! In control mode tmux does not draw anything. It prints line-oriented
//! notifications (`%output %3 …`, `%window-add @2`, …) and answers each
//! command in a `%begin` / `%end` (or `%error`) block. That lets a terminal
//! show every tmux pane in a native pane of its own while the session keeps
//! living on the server, locally or on a remote host.
//!
//! * [`ControlParser`] turns the byte stream into [`Message`]s. It is pure
//!   and tested against recorded protocol samples.
//! * [`Layout`] parses `#{window_layout}` strings into a split tree.
//! * [`ControlClient`] runs `tmux -C` through a [`MuxTarget`] (local, SSH or
//!   WSL), matches replies to commands, routes pane output straight into
//!   per-pane sinks and reports everything else as [`ControlEvent`]s.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context as _;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::Mutex;

use crate::askpass::{AskpassMode, CHANNEL_ENV};
use crate::mux::{MuxTarget, SEP, exact_session};
use crate::process::batch_command;

// ----- protocol ----------------------------------------------------------------

/// Undoes control-mode escaping: tmux writes bytes below 0x20 and `\` as
/// three-digit octal escapes (`\015`, `\134`). Other bytes are verbatim.
pub fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        if b == b'\\'
            && let Some(digits) = data.get(i + 1..i + 4)
            && digits.iter().all(|d| (b'0'..=b'7').contains(d))
        {
            let value = digits.iter().fold(0u32, |acc, d| acc * 8 + u32::from(d - b'0'));
            out.push(value as u8);
            i += 4;
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

/// A notification from tmux. Ids are numeric: `%3` is pane 3, `@2` is
/// window 2 and `$1` is session 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEvent {
    /// Output of a pane that has no sink (see [`ControlClient::attach_pane`]).
    Output {
        pane: u32,
        data: Vec<u8>,
    },
    WindowAdd(u32),
    WindowClose(u32),
    WindowRenamed {
        window: u32,
        name: String,
    },
    UnlinkedWindowAdd(u32),
    UnlinkedWindowClose(u32),
    UnlinkedWindowRenamed {
        window: u32,
        name: String,
    },
    LayoutChange {
        window: u32,
        layout: String,
        visible_layout: Option<String>,
        flags: String,
    },
    WindowPaneChanged {
        window: u32,
        pane: u32,
    },
    SessionChanged {
        session: u32,
        name: String,
    },
    SessionRenamed {
        name: String,
    },
    SessionsChanged,
    SessionWindowChanged {
        session: u32,
        window: u32,
    },
    PaneModeChanged(u32),
    ClientDetached(String),
    Pause(u32),
    Continue(u32),
    /// The control client ended (detached, session gone, connection lost).
    Exit(Option<String>),
    /// A notification this parser does not model; the raw line.
    Other(String),
}

/// The answer to one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub number: u64,
    /// `true` when the command came from this client (flag bit 0); the
    /// block for the command on tmux's own command line has it unset.
    pub from_client: bool,
    pub ok: bool,
    pub lines: Vec<Vec<u8>>,
}

impl Reply {
    pub fn text(&self) -> Vec<String> {
        self.lines.iter().map(|l| String::from_utf8_lossy(l).into_owned()).collect()
    }

    pub fn message(&self) -> String {
        self.text().join("\n")
    }
}

/// One parsed unit of the control stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Event(ControlEvent),
    Reply(Reply),
}

/// Incremental parser; feed it arbitrary chunks of tmux's stdout.
#[derive(Debug, Default)]
pub struct ControlParser {
    partial: Vec<u8>,
    block: Option<OpenBlock>,
}

#[derive(Debug)]
struct OpenBlock {
    number: u64,
    from_client: bool,
    lines: Vec<Vec<u8>>,
}

fn guard_fields(line: &str) -> Option<(u64, bool)> {
    // "<time> <number> <flags>"
    let mut f = line.split_ascii_whitespace();
    let _time = f.next()?;
    let number = f.next()?.parse().ok()?;
    let flags: u32 = f.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    Some((number, flags & 1 == 1))
}

fn id(token: &str, sigil: char) -> Option<u32> {
    token.strip_prefix(sigil)?.parse().ok()
}

impl ControlParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses every complete line in `bytes`; incomplete tails are kept.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<Message>) {
        self.partial.extend_from_slice(bytes);
        let mut start = 0;
        while let Some(pos) = self.partial[start..].iter().position(|&b| b == b'\n') {
            let line = self.partial[start..start + pos].to_vec();
            start += pos + 1;
            if let Some(m) = self.line(&line) {
                out.push(m);
            }
        }
        self.partial.drain(..start);
    }

    /// Parses one line (without its newline).
    pub fn line(&mut self, mut line: &[u8]) -> Option<Message> {
        if let Some(rest) = line.strip_suffix(b"\r") {
            line = rest;
        }
        // `tmux -CC` wraps the stream in a DCS (`ESC P 1000 p … ESC \`).
        if let Some(rest) = line.strip_prefix(b"\x1bP1000p") {
            line = rest;
        }
        if line == b"\x1b\\" {
            return None;
        }

        if let Some(block) = self.block.as_mut() {
            for (guard, ok) in [(&b"%end "[..], true), (&b"%error "[..], false)] {
                if let Some(rest) = line.strip_prefix(guard)
                    && guard_fields(&String::from_utf8_lossy(rest)).is_some_and(|(n, _)| n == block.number)
                {
                    let block = self.block.take()?;
                    return Some(Message::Reply(Reply {
                        number: block.number,
                        from_client: block.from_client,
                        ok,
                        lines: block.lines,
                    }));
                }
            }
            block.lines.push(line.to_vec());
            return None;
        }

        if let Some(rest) = line.strip_prefix(b"%begin ") {
            let (number, from_client) = guard_fields(&String::from_utf8_lossy(rest))?;
            self.block = Some(OpenBlock { number, from_client, lines: Vec::new() });
            return None;
        }
        if line.is_empty() {
            return None;
        }
        Some(Message::Event(parse_event(line)))
    }
}

/// Splits `%name rest` into the name and the remaining bytes.
fn split_word(line: &[u8]) -> (&[u8], &[u8]) {
    match line.iter().position(|&b| b == b' ') {
        Some(i) => (&line[..i], &line[i + 1..]),
        None => (line, &[]),
    }
}

/// Parses a notification line (outside a reply block).
pub fn parse_event(line: &[u8]) -> ControlEvent {
    let (name, rest) = split_word(line);
    match name {
        b"%output" => {
            let (pane, data) = split_word(rest);
            if let Some(pane) = id(&String::from_utf8_lossy(pane), '%') {
                return ControlEvent::Output { pane, data: unescape(data) };
            }
        }
        b"%extended-output" => {
            // %extended-output %<pane> <age> ... : <data>
            let (pane, tail) = split_word(rest);
            if let Some(pane) = id(&String::from_utf8_lossy(pane), '%')
                && let Some(sep) = tail.windows(3).position(|w| w == b" : ")
            {
                return ControlEvent::Output { pane, data: unescape(&tail[sep + 3..]) };
            }
        }
        _ => {}
    }

    let text = String::from_utf8_lossy(line).into_owned();
    let mut words = text.splitn(2, ' ');
    let name = words.next().unwrap_or_default();
    let rest = words.next().unwrap_or_default();
    let mut f = rest.split(' ');
    let first = f.next().unwrap_or_default();
    let tail = || rest.split_once(' ').map(|(_, t)| t.to_owned()).unwrap_or_default();
    let event = match name {
        "%window-add" => id(first, '@').map(ControlEvent::WindowAdd),
        "%window-close" => id(first, '@').map(ControlEvent::WindowClose),
        "%unlinked-window-add" => id(first, '@').map(ControlEvent::UnlinkedWindowAdd),
        "%unlinked-window-close" => id(first, '@').map(ControlEvent::UnlinkedWindowClose),
        "%window-renamed" => id(first, '@').map(|window| ControlEvent::WindowRenamed { window, name: tail() }),
        "%unlinked-window-renamed" => {
            id(first, '@').map(|window| ControlEvent::UnlinkedWindowRenamed { window, name: tail() })
        }
        "%layout-change" => id(first, '@').and_then(|window| {
            let layout = f.next()?.to_owned();
            let visible_layout = f.next().map(str::to_owned);
            let flags = f.next().unwrap_or_default().to_owned();
            Some(ControlEvent::LayoutChange { window, layout, visible_layout, flags })
        }),
        "%window-pane-changed" => id(first, '@')
            .and_then(|window| Some(ControlEvent::WindowPaneChanged { window, pane: id(f.next()?, '%')? })),
        "%session-changed" => id(first, '$').map(|session| ControlEvent::SessionChanged { session, name: tail() }),
        "%session-renamed" => Some(ControlEvent::SessionRenamed {
            // tmux ≥ 3.3 prefixes the session id.
            name: if id(first, '$').is_some() { tail() } else { rest.to_owned() },
        }),
        "%sessions-changed" => Some(ControlEvent::SessionsChanged),
        "%session-window-changed" => id(first, '$')
            .and_then(|session| Some(ControlEvent::SessionWindowChanged { session, window: id(f.next()?, '@')? })),
        "%pane-mode-changed" => id(first, '%').map(ControlEvent::PaneModeChanged),
        "%client-detached" => Some(ControlEvent::ClientDetached(rest.to_owned())),
        "%pause" => id(first, '%').map(ControlEvent::Pause),
        "%continue" => id(first, '%').map(ControlEvent::Continue),
        "%exit" => Some(ControlEvent::Exit((!rest.is_empty()).then(|| rest.to_owned()))),
        _ => None,
    };
    event.unwrap_or(ControlEvent::Other(text))
}

// ----- layouts -------------------------------------------------------------------

/// A node of a `#{window_layout}` tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub width: u16,
    pub height: u16,
    pub x: u16,
    pub y: u16,
    pub content: LayoutContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutContent {
    Pane(u32),
    /// Side by side (`{…}`).
    Columns(Vec<Layout>),
    /// Stacked (`[…]`).
    Rows(Vec<Layout>),
}

struct LayoutCursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl LayoutCursor<'_> {
    fn number(&mut self) -> Option<u32> {
        let start = self.i;
        while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    fn cell(&mut self) -> Option<Layout> {
        let width = self.number()? as u16;
        self.eat(b'x')?;
        let height = self.number()? as u16;
        self.eat(b',')?;
        let x = self.number()? as u16;
        self.eat(b',')?;
        let y = self.number()? as u16;
        let content = match self.s.get(self.i) {
            Some(b',') => {
                self.i += 1;
                LayoutContent::Pane(self.number()?)
            }
            Some(&open @ (b'{' | b'[')) => {
                self.i += 1;
                let close = if open == b'{' { b'}' } else { b']' };
                let mut children = vec![self.cell()?];
                while self.eat(b',').is_some() {
                    children.push(self.cell()?);
                }
                self.eat(close)?;
                if open == b'{' { LayoutContent::Columns(children) } else { LayoutContent::Rows(children) }
            }
            _ => return None,
        };
        Some(Layout { width, height, x, y, content })
    }
}

impl Layout {
    /// Parses `b25d,80x24,0,0{40x24,0,0,1,39x24,41,0,2}` (the checksum
    /// prefix is optional).
    pub fn parse(s: &str) -> Option<Layout> {
        let body = match s.split_once(',') {
            Some((sum, rest)) if sum.len() == 4 && sum.bytes().all(|b| b.is_ascii_hexdigit()) && !sum.contains('x') => {
                rest
            }
            _ => s,
        };
        let mut cursor = LayoutCursor { s: body.as_bytes(), i: 0 };
        let layout = cursor.cell()?;
        (cursor.i == body.len()).then_some(layout)
    }

    /// Pane ids in visual order.
    pub fn panes(&self) -> Vec<u32> {
        match &self.content {
            LayoutContent::Pane(p) => vec![*p],
            LayoutContent::Columns(c) | LayoutContent::Rows(c) => c.iter().flat_map(Layout::panes).collect(),
        }
    }

    pub fn find(&self, pane: u32) -> Option<&Layout> {
        match &self.content {
            LayoutContent::Pane(p) => (*p == pane).then_some(self),
            LayoutContent::Columns(c) | LayoutContent::Rows(c) => c.iter().find_map(|l| l.find(pane)),
        }
    }

    /// Same tree shape and pane ids (sizes ignored).
    pub fn same_shape(&self, other: &Layout) -> bool {
        match (&self.content, &other.content) {
            (LayoutContent::Pane(a), LayoutContent::Pane(b)) => a == b,
            (LayoutContent::Columns(a), LayoutContent::Columns(b))
            | (LayoutContent::Rows(a), LayoutContent::Rows(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_shape(y))
            }
            _ => false,
        }
    }

    /// The window size that gives every pane the size in `wanted` (panes
    /// missing from it keep their current size). tmux draws a one-cell
    /// border between neighbours.
    pub fn window_size_for(&self, wanted: &HashMap<u32, (u16, u16)>) -> (u16, u16) {
        match &self.content {
            LayoutContent::Pane(p) => wanted.get(p).copied().unwrap_or((self.width, self.height)),
            LayoutContent::Columns(c) => {
                let sizes: Vec<_> = c.iter().map(|l| l.window_size_for(wanted)).collect();
                let w = sizes.iter().map(|s| s.0).sum::<u16>() + (sizes.len() as u16).saturating_sub(1);
                (w, sizes.iter().map(|s| s.1).max().unwrap_or(1))
            }
            LayoutContent::Rows(c) => {
                let sizes: Vec<_> = c.iter().map(|l| l.window_size_for(wanted)).collect();
                let h = sizes.iter().map(|s| s.1).sum::<u16>() + (sizes.len() as u16).saturating_sub(1);
                (sizes.iter().map(|s| s.0).max().unwrap_or(1), h)
            }
        }
    }
}

// ----- client --------------------------------------------------------------------

/// Quotes one argument for tmux's command parser.
pub fn quote(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// A window as listed by [`ControlClient::list_windows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlWindow {
    pub id: u32,
    pub index: u32,
    pub active: bool,
    pub layout: String,
    pub name: String,
}

impl ControlWindow {
    pub const FORMAT: &'static str =
        "#{window_id}|:|#{window_index}|:|#{window_active}|:|#{window_layout}|:|#{window_name}";

    pub fn parse(line: &str) -> Option<Self> {
        let mut f = line.splitn(5, SEP);
        Some(Self {
            id: id(f.next()?.trim(), '@')?,
            index: f.next()?.trim().parse().ok()?,
            active: f.next()?.trim() == "1",
            layout: f.next()?.to_owned(),
            name: f.next().unwrap_or_default().to_owned(),
        })
    }
}

/// A pane as listed by [`ControlClient::list_panes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPane {
    pub id: u32,
    pub window: u32,
    pub width: u16,
    pub height: u16,
    pub active: bool,
    pub command: String,
}

impl ControlPane {
    pub const FORMAT: &'static str =
        "#{pane_id}|:|#{window_id}|:|#{pane_width}|:|#{pane_height}|:|#{pane_active}|:|#{pane_current_command}";

    pub fn parse(line: &str) -> Option<Self> {
        let mut f = line.splitn(6, SEP);
        Some(Self {
            id: id(f.next()?.trim(), '%')?,
            window: id(f.next()?.trim(), '@')?,
            width: f.next()?.trim().parse().ok()?,
            height: f.next()?.trim().parse().ok()?,
            active: f.next()?.trim() == "1",
            command: f.next().unwrap_or_default().to_owned(),
        })
    }
}

/// Cursor and mode state used to place restored pane content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct PaneState {
    x: u16,
    y: u16,
    height: u16,
    alternate: bool,
    app_cursor: bool,
    cursor_hidden: bool,
}

impl PaneState {
    const FORMAT: &'static str =
        "#{cursor_x}|:|#{cursor_y}|:|#{pane_height}|:|#{alternate_on}|:|#{keypad_cursor_flag}|:|#{cursor_flag}";

    fn parse(line: &str) -> Option<Self> {
        let mut f = line.split(SEP).map(str::trim);
        Some(Self {
            x: f.next()?.parse().ok()?,
            y: f.next()?.parse().ok()?,
            height: f.next()?.parse().ok()?,
            alternate: f.next()? == "1",
            app_cursor: f.next() == Some("1"),
            cursor_hidden: f.next() == Some("0"),
        })
    }
}

/// Turns `capture-pane -p -e -J` lines into bytes that reproduce the pane
/// in a fresh terminal, with the cursor where tmux has it.
fn restore_bytes(lines: &[Vec<u8>], state: Option<PaneState>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut lines = lines;
    if let Some(s) = state.filter(|s| s.alternate) {
        out.extend_from_slice(b"\x1b[?1049h\x1b[H\x1b[2J");
        lines = &lines[lines.len().saturating_sub(s.height as usize)..];
    }
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(line);
    }
    out.extend_from_slice(b"\x1b[0m");
    if let Some(s) = state {
        let shown = lines.len().min(s.height as usize) as u16;
        let up = shown.saturating_sub(1).saturating_sub(s.y);
        if up > 0 {
            out.extend_from_slice(format!("\x1b[{up}A").as_bytes());
        }
        out.extend_from_slice(format!("\x1b[{}G", s.x + 1).as_bytes());
        if s.app_cursor {
            out.extend_from_slice(b"\x1b[?1h");
        }
        if s.cursor_hidden {
            out.extend_from_slice(b"\x1b[?25l");
        }
    }
    out
}

/// Receives a pane's output (already unescaped).
pub type PaneSink = Box<dyn FnMut(&[u8]) + Send>;

enum Pending {
    Discard(&'static str),
    Reply(Sender<Reply>),
    PaneState(u32),
    Capture(u32),
}

struct Route {
    sink: PaneSink,
    live: bool,
    state: Option<PaneState>,
}

struct Inner {
    /// Lock order: `pending`, then `stdin`.
    pending: Mutex<VecDeque<Pending>>,
    stdin: Mutex<Option<ChildStdin>>,
    routes: Mutex<HashMap<u32, Route>>,
    child: Mutex<Option<Child>>,
    connected: AtomicBool,
    /// Why the client went away (tmux's message, e.g. `can't find session`).
    exit_reason: Mutex<Option<String>>,
}

/// How [`ControlClient::connect`] reaches the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachMode {
    /// `new-session -A`: attach, creating the session when missing.
    AttachOrCreate,
    /// `attach-session`: fail when the session does not exist.
    Attach,
}

/// Maximum bytes of input per `send-keys -H` command.
const INPUT_CHUNK: usize = 256;

/// Extra time the first reply may take while ssh waits for the user to
/// answer a password or host key question.
const SIGN_IN_GRACE: Duration = Duration::from_secs(5 * 60);

/// A live `tmux -C` client attached to one session.
pub struct ControlClient {
    inner: Arc<Inner>,
    events: Receiver<ControlEvent>,
    session: String,
    target: String,
    /// Added to the timeout of calls until one has been answered: ssh may
    /// be asking the user first.
    sign_in_grace: Mutex<Duration>,
}

impl ControlClient {
    /// The argv that starts a control client for `session`.
    pub fn argv(session: &str, mode: AttachMode) -> Vec<String> {
        let target = exact_session(session);
        let parts: &[&str] = match mode {
            AttachMode::AttachOrCreate => &["tmux", "-C", "new-session", "-A", "-s", session],
            AttachMode::Attach => &["tmux", "-C", "attach-session", "-t", &target],
        };
        parts.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Starts `tmux -C` on `target` and attaches to `session`. The user
    /// started it, so ssh may ask them for a password through RedShell.
    pub fn connect(target: &MuxTarget, session: &str, mode: AttachMode) -> anyhow::Result<Self> {
        let spec = target.piped(Self::argv(session, mode), AskpassMode::Interactive { pane: None });
        let sign_in_grace = if spec.env.contains_key(CHANNEL_ENV) { SIGN_IN_GRACE } else { Duration::ZERO };
        let mut cmd = batch_command(&spec);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if matches!(target, MuxTarget::Local) {
            // A nested client would refuse to start, and tmux wants a TERM.
            cmd.env_remove("TMUX");
            if std::env::var_os("TERM").is_none() {
                cmd.env("TERM", "xterm-256color");
            }
        }
        let mut child = cmd.spawn().with_context(|| format!("failed to start `{}`", spec.display()))?;
        let stdout = child.stdout.take().context("tmux stdout")?;
        let stderr = child.stderr.take().context("tmux stderr")?;
        let stdin = child.stdin.take().context("tmux stdin")?;

        let inner = Arc::new(Inner {
            pending: Mutex::new(VecDeque::new()),
            stdin: Mutex::new(Some(stdin)),
            routes: Mutex::new(HashMap::new()),
            child: Mutex::new(Some(child)),
            connected: AtomicBool::new(true),
            exit_reason: Mutex::new(None),
        });

        let errors = Arc::new(Mutex::new(String::new()));
        {
            let errors = errors.clone();
            std::thread::Builder::new().name("redshell-tmux-err".into()).spawn(move || {
                let mut buf = String::new();
                let _ = BufReader::new(stderr).read_to_string(&mut buf);
                *errors.lock() = buf;
            })?;
        }

        let (tx, rx) = unbounded();
        {
            let inner = inner.clone();
            std::thread::Builder::new().name("redshell-tmux-cc".into()).spawn(move || {
                let reason = read_loop(stdout, &inner, &tx);
                inner.connected.store(false, Ordering::Release);
                // Ends every pane stream; waiting requests fail once the
                // reason is known, so they can report it.
                inner.routes.lock().clear();
                *inner.stdin.lock() = None;
                if let Some(mut child) = inner.child.lock().take() {
                    let _ = child.wait();
                }
                let reason = reason.or_else(|| {
                    // Give the stderr reader a moment to finish.
                    std::thread::sleep(Duration::from_millis(50));
                    let err = errors.lock().trim().to_owned();
                    (!err.is_empty()).then_some(err)
                });
                inner.exit_reason.lock().clone_from(&reason);
                inner.pending.lock().clear();
                let _ = tx.send(ControlEvent::Exit(reason));
            })?;
        }

        Ok(Self {
            inner,
            events: rx,
            session: session.to_owned(),
            target: target.label(),
            sign_in_grace: Mutex::new(sign_in_grace),
        })
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    /// Label of the target the client runs on (`local`, host name, WSL).
    pub fn target_label(&self) -> &str {
        &self.target
    }

    pub fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    /// Notifications. Ends with [`ControlEvent::Exit`].
    pub fn events(&self) -> &Receiver<ControlEvent> {
        &self.events
    }

    fn send(&self, command: &str, pending: Pending) -> anyhow::Result<()> {
        anyhow::ensure!(!command.contains('\n'), "tmux command contains a newline");
        let mut queue = self.inner.pending.lock();
        let mut stdin = self.inner.stdin.lock();
        let w = stdin.as_mut().context("tmux control client is not connected")?;
        w.write_all(command.as_bytes()).and_then(|_| w.write_all(b"\n")).and_then(|_| w.flush())?;
        queue.push_back(pending);
        Ok(())
    }

    /// Sends a command whose reply is only logged on error.
    pub fn execute(&self, command: &str) {
        let name = command.split(' ').next().unwrap_or_default();
        // Commands used here are 'static words; keep the log label small.
        let label: &'static str = match name {
            "send-keys" => "send-keys",
            "refresh-client" => "refresh-client",
            "resize-pane" => "resize-pane",
            _ => "command",
        };
        if let Err(err) = self.send(command, Pending::Discard(label)) {
            log::debug!("tmux: {err:#}");
        }
    }

    /// Sends a command; the reply arrives on the returned channel.
    pub fn request(&self, command: &str) -> anyhow::Result<Receiver<Reply>> {
        let (tx, rx) = bounded(1);
        self.send(command, Pending::Reply(tx))?;
        Ok(rx)
    }

    /// Sends a command and waits for a successful reply.
    pub fn call(&self, command: &str, timeout: Duration) -> anyhow::Result<Reply> {
        let timeout = timeout + *self.sign_in_grace.lock();
        let reply =
            self.request(command)?.recv_timeout(timeout).map_err(|_| match self.inner.exit_reason.lock().clone() {
                Some(reason) => anyhow::anyhow!("{reason}"),
                None => anyhow::anyhow!("tmux did not answer `{command}`"),
            })?;
        *self.sign_in_grace.lock() = Duration::ZERO;
        anyhow::ensure!(reply.ok, "{}", reply.message());
        Ok(reply)
    }

    pub fn list_windows(&self) -> anyhow::Result<Vec<ControlWindow>> {
        let cmd = format!("list-windows -t {} -F {}", quote(&self.session), quote(ControlWindow::FORMAT));
        Ok(self.call(&cmd, Duration::from_secs(10))?.text().iter().filter_map(|l| ControlWindow::parse(l)).collect())
    }

    /// One window by id (`None` once it is gone).
    pub fn window(&self, window: u32) -> anyhow::Result<Option<ControlWindow>> {
        Ok(self.list_windows()?.into_iter().find(|w| w.id == window))
    }

    /// Every pane of the session.
    pub fn list_panes(&self) -> anyhow::Result<Vec<ControlPane>> {
        let cmd = format!("list-panes -s -t {} -F {}", quote(&self.session), quote(ControlPane::FORMAT));
        Ok(self.call(&cmd, Duration::from_secs(10))?.text().iter().filter_map(|l| ControlPane::parse(l)).collect())
    }

    /// Types raw bytes into a pane (`send-keys -H`, chunked).
    pub fn send_input(&self, pane: u32, bytes: &[u8]) {
        for chunk in bytes.chunks(INPUT_CHUNK) {
            let mut cmd = format!("send-keys -t %{pane} -H");
            for b in chunk {
                cmd.push_str(&format!(" {b:02x}"));
            }
            self.execute(&cmd);
        }
    }

    /// Sets the size tmux uses for `window` on this client. The client's own
    /// size is set too: tmux 3.2 ignores the per-window form and sizes every
    /// window from the client, newer ones give `window` its own size.
    pub fn resize_window(&self, window: u32, cols: u16, rows: u16) {
        self.resize_client(cols, rows);
        self.execute(&format!("refresh-client -C @{window}:{cols}x{rows}"));
    }

    /// Sets the size of the whole client.
    pub fn resize_client(&self, cols: u16, rows: u16) {
        self.execute(&format!("refresh-client -C {cols}x{rows}"));
    }

    pub fn resize_pane(&self, pane: u32, cols: u16, rows: u16) {
        self.execute(&format!("resize-pane -t %{pane} -x {cols} -y {rows}"));
    }

    /// The command that captures a pane with colours, wrapped lines joined
    /// and `history` lines of scrollback.
    pub fn capture_command(pane: u32, history: usize) -> String {
        format!("capture-pane -p -e -J -t %{pane} -S -{history}")
    }

    /// Captures a pane (blocking).
    pub fn capture(&self, pane: u32, history: usize) -> anyhow::Result<Vec<u8>> {
        let reply = self.call(&Self::capture_command(pane, history), Duration::from_secs(10))?;
        Ok(restore_bytes(&reply.lines, None))
    }

    /// Streams a pane into `sink`: first its current content and scrollback
    /// (so the native view starts where tmux is), then live output.
    pub fn attach_pane(&self, pane: u32, history: usize, sink: PaneSink) -> anyhow::Result<()> {
        self.inner.routes.lock().insert(pane, Route { sink, live: false, state: None });
        let state = format!("display-message -p -t %{pane} {}", quote(PaneState::FORMAT));
        self.send(&state, Pending::PaneState(pane))?;
        self.send(&Self::capture_command(pane, history), Pending::Capture(pane))
    }

    /// Stops streaming a pane; its sink is dropped. The tmux pane lives on.
    pub fn detach_pane(&self, pane: u32) {
        self.inner.routes.lock().remove(&pane);
    }

    pub fn new_window(&self) {
        self.execute(&format!("new-window -t {}", quote(&format!("{}:", self.session))));
    }

    pub fn split_pane(&self, pane: u32, side_by_side: bool) {
        self.execute(&format!("split-window {} -t %{pane}", if side_by_side { "-h" } else { "-v" }));
    }

    pub fn kill_window(&self, window: u32) {
        self.execute(&format!("kill-window -t @{window}"));
    }

    pub fn kill_pane(&self, pane: u32) {
        self.execute(&format!("kill-pane -t %{pane}"));
    }

    pub fn select_window(&self, window: u32) {
        self.execute(&format!("select-window -t @{window}"));
    }

    pub fn select_pane(&self, pane: u32) {
        self.execute(&format!("select-pane -t %{pane}"));
    }

    pub fn rename_window(&self, window: u32, name: &str) {
        self.execute(&format!("rename-window -t @{window} {}", quote(name)));
    }

    /// Detaches; the session keeps running on the server.
    pub fn detach(&self) {
        self.execute("detach-client");
        *self.inner.stdin.lock() = None;
    }
}

impl Drop for ControlClient {
    fn drop(&mut self) {
        // Closing stdin makes tmux detach the control client.
        *self.inner.stdin.lock() = None;
    }
}

/// Reads tmux's stdout until EOF. Returns the `%exit` reason, if any.
fn read_loop(stdout: impl Read, inner: &Inner, events: &Sender<ControlEvent>) -> Option<String> {
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut parser = ControlParser::new();
    let mut line = Vec::with_capacity(4096);
    let mut exit = None;
    // The error of the command that started the client (`attach-session`
    // on a missing session): the real reason when tmux exits right after.
    let mut startup_error = None;
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        match parser.line(&line) {
            None => {}
            Some(Message::Event(ControlEvent::Output { pane, data })) => {
                let mut routes = inner.routes.lock();
                match routes.get_mut(&pane) {
                    // Output that predates the capture is part of it.
                    Some(route) if route.live => (route.sink)(&data),
                    Some(_) => {}
                    None => {
                        drop(routes);
                        let _ = events.send(ControlEvent::Output { pane, data });
                    }
                }
            }
            Some(Message::Event(ev)) => {
                if let ControlEvent::Exit(reason) = &ev {
                    exit = Some(reason.clone());
                    continue;
                }
                let _ = events.send(ev);
            }
            Some(Message::Reply(reply)) => {
                if !reply.from_client {
                    if !reply.ok {
                        startup_error = Some(reply.message());
                    }
                    continue;
                }
                let Some(pending) = inner.pending.lock().pop_front() else { continue };
                match pending {
                    Pending::Discard(label) => {
                        if !reply.ok {
                            log::debug!("tmux {label}: {}", reply.message());
                        }
                    }
                    Pending::Reply(tx) => {
                        let _ = tx.send(reply);
                    }
                    Pending::PaneState(pane) => {
                        if let Some(route) = inner.routes.lock().get_mut(&pane) {
                            route.state = reply.text().first().and_then(|l| PaneState::parse(l));
                        }
                    }
                    Pending::Capture(pane) => {
                        if let Some(route) = inner.routes.lock().get_mut(&pane) {
                            if reply.ok {
                                (route.sink)(&restore_bytes(&reply.lines, route.state));
                            }
                            route.live = true;
                        }
                    }
                }
            }
        }
    }
    exit.flatten().or(startup_error).or(Some("tmux control client exited".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorded `tmux -C new-session` transcript (tmux 3.4).
    const SAMPLE: &str = "%begin 1796041687 264 0\n\
%end 1796041687 264 0\n\
%window-add @0\n\
%sessions-changed\n\
%session-changed $0 ctl test\n\
%begin 1796041687 270 1\n\
@0|:|bash\n\
%end 1796041687 270 1\n\
%output %0 root@vm:~# echo hi\\015\\012\\033[?2004l\\015hi\\015\\012\n\
%begin 1796041687 273 1\n\
%0 100x30\n\
%end 1796041687 273 1\n\
%begin 1796041687 276 1\n\
parse error: unknown command: foo\n\
%error 1796041687 276 1\n\
%layout-change @0 a87d,100x30,0,0,0 a87d,100x30,0,0,0 *\n\
%window-renamed @0 my window\n\
%exit\n";

    fn parse_all(input: &[u8]) -> Vec<Message> {
        let mut p = ControlParser::new();
        let mut out = Vec::new();
        p.push(input, &mut out);
        out
    }

    #[test]
    fn unescapes_octal() {
        assert_eq!(unescape(br"a\015\012b\134c"), b"a\r\nb\\c");
        assert_eq!(unescape(br"\033[1m"), b"\x1b[1m");
        // Not an escape: kept verbatim.
        assert_eq!(unescape(br"x\9y\01"), br"x\9y\01");
        assert_eq!(unescape("é".as_bytes()), "é".as_bytes());
    }

    #[test]
    fn parses_recorded_session() {
        let msgs = parse_all(SAMPLE.as_bytes());
        let ev = |i: usize| match &msgs[i] {
            Message::Event(e) => e.clone(),
            other => panic!("expected event at {i}, got {other:?}"),
        };
        let Message::Reply(initial) = &msgs[0] else { panic!() };
        assert!(!initial.from_client && initial.ok && initial.lines.is_empty());
        assert_eq!(ev(1), ControlEvent::WindowAdd(0));
        assert_eq!(ev(2), ControlEvent::SessionsChanged);
        assert_eq!(ev(3), ControlEvent::SessionChanged { session: 0, name: "ctl test".into() });
        let Message::Reply(list) = &msgs[4] else { panic!() };
        assert!(list.from_client && list.ok);
        assert_eq!(list.number, 270);
        assert_eq!(list.text(), ["@0|:|bash"]);
        assert_eq!(
            ev(5),
            ControlEvent::Output { pane: 0, data: b"root@vm:~# echo hi\r\n\x1b[?2004l\rhi\r\n".to_vec() }
        );
        let Message::Reply(panes) = &msgs[6] else { panic!() };
        assert_eq!(panes.text(), ["%0 100x30"], "lines starting with % inside a block are data");
        let Message::Reply(err) = &msgs[7] else { panic!() };
        assert!(!err.ok);
        assert_eq!(err.message(), "parse error: unknown command: foo");
        assert_eq!(
            ev(8),
            ControlEvent::LayoutChange {
                window: 0,
                layout: "a87d,100x30,0,0,0".into(),
                visible_layout: Some("a87d,100x30,0,0,0".into()),
                flags: "*".into()
            }
        );
        assert_eq!(ev(9), ControlEvent::WindowRenamed { window: 0, name: "my window".into() });
        assert_eq!(ev(10), ControlEvent::Exit(None));
        assert_eq!(msgs.len(), 11);
    }

    #[test]
    fn handles_split_chunks_and_crlf() {
        let mut p = ControlParser::new();
        let mut out = Vec::new();
        for chunk in SAMPLE.replace('\n', "\r\n").as_bytes().chunks(7) {
            p.push(chunk, &mut out);
        }
        assert_eq!(out, parse_all(SAMPLE.as_bytes()));
    }

    #[test]
    fn block_ends_only_on_its_own_number() {
        let msgs = parse_all(b"%begin 1 5 1\n%end 1 4 1\nstill data\n%end 1 5 1\n");
        let Message::Reply(r) = &msgs[0] else { panic!() };
        assert_eq!(r.text(), ["%end 1 4 1", "still data"]);
    }

    #[test]
    fn dcs_wrapper_of_cc_mode() {
        let msgs = parse_all(b"\x1bP1000p%begin 1 1 0\n%end 1 1 0\n%window-add @3\n\x1b\\\n");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1], Message::Event(ControlEvent::WindowAdd(3)));
    }

    #[test]
    fn other_notifications() {
        let cases: Vec<(&[u8], ControlEvent)> = vec![
            (b"%extended-output %7 120 : ab\\033c", ControlEvent::Output { pane: 7, data: b"ab\x1bc".to_vec() }),
            (b"%window-close @4", ControlEvent::WindowClose(4)),
            (b"%unlinked-window-add @9", ControlEvent::UnlinkedWindowAdd(9)),
            (b"%unlinked-window-close @9", ControlEvent::UnlinkedWindowClose(9)),
            (b"%unlinked-window-renamed @9 x y", ControlEvent::UnlinkedWindowRenamed { window: 9, name: "x y".into() }),
            (b"%window-pane-changed @1 %5", ControlEvent::WindowPaneChanged { window: 1, pane: 5 }),
            (b"%session-window-changed $2 @6", ControlEvent::SessionWindowChanged { session: 2, window: 6 }),
            (b"%session-renamed $2 work", ControlEvent::SessionRenamed { name: "work".into() }),
            (b"%session-renamed old-style", ControlEvent::SessionRenamed { name: "old-style".into() }),
            (b"%pane-mode-changed %3", ControlEvent::PaneModeChanged(3)),
            (b"%client-detached /dev/pts/3", ControlEvent::ClientDetached("/dev/pts/3".into())),
            (b"%pause %3", ControlEvent::Pause(3)),
            (b"%continue %3", ControlEvent::Continue(3)),
            (b"%exit server exited", ControlEvent::Exit(Some("server exited".into()))),
            (b"%subscription-changed x", ControlEvent::Other("%subscription-changed x".into())),
            (b"%output %0 a b  c", ControlEvent::Output { pane: 0, data: b"a b  c".to_vec() }),
        ];
        for (line, expected) in cases {
            assert_eq!(parse_event(line), expected, "{}", String::from_utf8_lossy(line));
        }
    }

    #[test]
    fn parses_layouts() {
        let single = Layout::parse("a87d,100x30,0,0,0").unwrap();
        assert_eq!(single, Layout { width: 100, height: 30, x: 0, y: 0, content: LayoutContent::Pane(0) });

        let nested = Layout::parse("5e08,80x24,0,0{40x24,0,0,1,39x24,41,0[39x12,41,0,2,39x11,41,13,3]}").unwrap();
        assert_eq!(nested.panes(), [1, 2, 3]);
        let LayoutContent::Columns(cols) = &nested.content else { panic!() };
        assert!(matches!(&cols[1].content, LayoutContent::Rows(r) if r.len() == 2));
        assert_eq!(nested.find(3).map(|l| (l.width, l.height, l.y)), Some((39, 11, 13)));
        assert!(Layout::parse("80x24,0,0,7").is_some(), "checksum is optional");
        assert!(Layout::parse("garbage").is_none());
        assert!(Layout::parse("abcd,80x24,0,0{40x24,0,0,1").is_none());

        let other = Layout::parse("0000,100x50,0,0{50x50,0,0,1,49x50,51,0[49x25,51,0,2,49x24,51,26,3]}").unwrap();
        assert!(nested.same_shape(&other));
        assert!(!nested.same_shape(&single));
    }

    #[test]
    fn window_size_from_pane_sizes() {
        let l = Layout::parse("80x24,0,0{40x24,0,0,1,39x24,41,0[39x12,41,0,2,39x11,41,13,3]}").unwrap();
        let wanted = HashMap::from([(1, (50, 30)), (2, (60, 14)), (3, (60, 15))]);
        assert_eq!(l.window_size_for(&wanted), (111, 30));
        assert_eq!(l.window_size_for(&HashMap::new()), (80, 24));
    }

    #[test]
    fn list_formats() {
        let w = ControlWindow::parse("@3|:|2|:|1|:|a87d,100x30,0,0,0|:|my |:| name").unwrap();
        assert_eq!((w.id, w.index, w.active, w.name.as_str()), (3, 2, true, "my |:| name"));
        let p = ControlPane::parse("%5|:|@3|:|80|:|24|:|0|:|vim").unwrap();
        assert_eq!(p, ControlPane { id: 5, window: 3, width: 80, height: 24, active: false, command: "vim".into() });
        assert_eq!(quote("main"), "main");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(
            ControlClient::argv("a b", AttachMode::AttachOrCreate),
            ["tmux", "-C", "new-session", "-A", "-s", "a b"]
        );
        assert_eq!(ControlClient::argv("work", AttachMode::Attach), ["tmux", "-C", "attach-session", "-t", "=work"]);
    }

    #[test]
    fn restore_places_cursor() {
        let lines = vec![b"$ ls".to_vec(), b"a b".to_vec(), b"$ ".to_vec(), Vec::new()];
        let state = PaneState { x: 2, y: 2, height: 4, ..Default::default() };
        let out = String::from_utf8(restore_bytes(&lines, Some(state))).unwrap();
        assert_eq!(out, "$ ls\r\na b\r\n$ \r\n\x1b[0m\x1b[1A\x1b[3G");

        let alt = PaneState { x: 0, y: 0, height: 2, alternate: true, app_cursor: true, ..Default::default() };
        let out = String::from_utf8(restore_bytes(&lines, Some(alt))).unwrap();
        assert!(out.starts_with("\x1b[?1049h\x1b[H\x1b[2J$ \r\n"), "{out:?}");
        assert!(out.ends_with("\x1b[1A\x1b[1G\x1b[?1h"));
        assert_eq!(PaneState::parse("3|:|4|:|24|:|0|:|1|:|1").map(|s| (s.x, s.y, s.app_cursor)), Some((3, 4, true)));
    }

    /// Runs tmux against the server [`ControlClient`] uses (not the one of
    /// an enclosing tmux).
    #[cfg(unix)]
    fn tmux(args: &[&str]) -> std::process::Output {
        std::process::Command::new("tmux").args(args).env_remove("TMUX").output().unwrap()
    }

    /// Kills a test's tmux session when the test ends.
    #[cfg(unix)]
    struct Cleanup(String);

    #[cfg(unix)]
    impl Drop for Cleanup {
        fn drop(&mut self) {
            tmux(&["kill-session", "-t", &exact_session(&self.0)]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn live_local_tmux_if_installed() {
        if which::which("tmux").is_err() {
            return;
        }
        let _live = crate::LIVE_TMUX.lock();
        let name = format!("redshell-cc-test-{}", std::process::id());
        let _cleanup = Cleanup(name.clone());

        let client = ControlClient::connect(&MuxTarget::Local, &name, AttachMode::AttachOrCreate).unwrap();
        let windows = client.list_windows().unwrap();
        assert_eq!(windows.len(), 1);
        let layout = Layout::parse(&windows[0].layout).expect("layout parses");
        let pane = layout.panes()[0];
        assert_eq!(client.list_panes().unwrap()[0].id, pane);

        let window = windows[0].id;
        client.resize_window(window, 90, 20);
        let (tx, rx) = unbounded::<Vec<u8>>();
        client.attach_pane(pane, 100, Box::new(move |b| drop(tx.send(b.to_vec())))).unwrap();
        client.send_input(pane, b"echo native-$((6*7))-ok\r");

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("native-42-ok") {
            assert!(std::time::Instant::now() < deadline, "no output: {:?}", String::from_utf8_lossy(&seen));
            if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(100)) {
                seen.extend(chunk);
            }
        }
        let shown = tmux(&["capture-pane", "-p", "-t", &format!("={name}:")]);
        assert!(String::from_utf8_lossy(&shown.stdout).contains("native-42-ok"));
        let pane_info = client.list_panes().unwrap();
        assert_eq!((pane_info[0].width, pane_info[0].height), (90, 20));
        assert!(client.call("bogus-command", Duration::from_secs(5)).is_err());

        client.new_window();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            assert!(std::time::Instant::now() < deadline, "no %window-add");
            // The first %window-add announces the session's own window.
            if let Ok(ControlEvent::WindowAdd(id)) = client.events().recv_timeout(Duration::from_millis(100))
                && id != window
            {
                break;
            }
        }

        // Attach-only must neither create a missing session nor fall back to
        // tmux's prefix match (this name is a prefix of the live session).
        let missing = &name[..name.len() - 1];
        let _cleanup_missing = Cleanup(missing.to_owned());
        let other = ControlClient::connect(&MuxTarget::Local, missing, AttachMode::Attach).unwrap();
        let err = other.list_windows().expect_err("attached to a session that does not exist");
        assert!(format!("{err}").contains("can't find session"), "{err:#}");
        assert!(!tmux(&["has-session", "-t", &exact_session(missing)]).status.success(), "created {missing}");

        client.detach_pane(pane);
        drop(client);
    }
}
