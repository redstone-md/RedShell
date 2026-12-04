//! The terminal session object: PTY + VT state + I/O thread.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use alacritty_terminal::event::{Event as VtEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::Rgb;
use anyhow::Context as _;
use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::{Mutex, RwLock};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use redshell_core::{CommandSpec, SessionObserver};
use redshell_theme::TerminalPalette;

use crate::input::{InputModes, encode_paste};
use crate::links::{self, Link};
use crate::mouse::{MouseProtocol, MouseReport};
use crate::output::{OutputParser, Parsed, prompt_lines, row_text};
use crate::replay::{Replay, build_replay};
use crate::search::{self, SearchDirection, SearchQuery, SearchStatus};
use crate::snapshot::{Snapshot, SnapshotOptions, build_snapshot};

/// Notifications delivered to the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// New output is available; repaint.
    Wakeup,
    Title(String),
    ResetTitle,
    Bell,
    ClipboardStore(String),
    Cwd(String),
    CommandFinished(Option<i32>),
    /// The child exited (exit code when known).
    Exited(Option<i32>),
}

/// Grid size plus cell metrics in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for GridSize {
    fn default() -> Self {
        Self { cols: 100, rows: 30, cell_width: 8, cell_height: 18 }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

impl GridSize {
    fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: self.cols.saturating_mul(self.cell_width),
            pixel_height: self.rows.saturating_mul(self.cell_height),
        }
    }

    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

/// Characters that end a word for double-click selection. Unlike
/// alacritty's default, `:` is not one, so URLs, `host:port` and
/// `file.rs:12` select whole; `;` is.
const WORD_SEPARATORS: &str = ",│`|\"' ()[]{}<>\t;";

type SharedWriter = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

/// The other end of a terminal that is not backed by a local PTY, such as a
/// tmux pane driven through control mode. See [`Terminal::external`].
pub trait ExternalIo: Send + Sync + 'static {
    /// Input for the program (keys, pastes, mouse reports).
    fn write(&self, bytes: &[u8]);
    /// The view changed the grid size; when [`Self::sizes_grid`], the size
    /// the view would like.
    fn resize(&self, _size: GridSize) {}
    /// The terminal was killed or dropped; stop feeding it.
    fn close(&self) {}
    /// Whether the far end decides the grid's size (a session shared with
    /// other clients), through [`ExternalFeed::resize`] and
    /// [`ExternalFeed::reset`]. The view's size then only reaches
    /// [`Self::resize`] as a wish, and the grid keeps the far end's size.
    fn sizes_grid(&self) -> bool {
        false
    }
}

/// What goes into an external terminal, in order.
enum Feed {
    Output(Vec<u8>),
    Resize(u16, u16),
    Reset(u16, u16),
}

/// Delivers program output to an external terminal. The terminal exits
/// once every clone has been dropped.
#[derive(Clone)]
pub struct ExternalFeed(Sender<Feed>);

impl ExternalFeed {
    /// Returns `false` once the terminal is gone.
    pub fn feed(&self, bytes: &[u8]) -> bool {
        bytes.is_empty() || self.0.send(Feed::Output(bytes.to_vec())).is_ok()
    }

    /// The far end took `cols` × `rows`: the grid follows, after the output
    /// fed so far.
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        self.0.send(Feed::Resize(cols, rows)).is_ok()
    }

    /// Starts over after the output fed so far: a reset terminal of `cols`
    /// × `rows` with no scrollback, ready for a redraw of the far end's
    /// screen (fed next).
    pub fn reset(&self, cols: u16, rows: u16) -> bool {
        self.0.send(Feed::Reset(cols, rows)).is_ok()
    }
}

/// Adapts [`ExternalIo`] to the writer slot used for PTYs.
struct ExternalWriter(Arc<dyn ExternalIo>);

impl Write for ExternalWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// State shared between the UI handle, the VT listener and the I/O thread.
struct Shared {
    writer: SharedWriter,
    events: Sender<TerminalEvent>,
    observer: Mutex<Option<Box<dyn SessionObserver>>>,
    palette: RwLock<TerminalPalette>,
    size: RwLock<GridSize>,
    /// Set while a Wakeup is queued, so bursts of output coalesce.
    wake_pending: AtomicBool,
    /// Shell integration (OSC 133) detected.
    integrated: AtomicBool,
    bytes_out: AtomicU64,
    /// Answer terminal queries (DA, colour and size reports). Off for
    /// external terminals whose far end (tmux) answers them itself.
    answers_queries: AtomicBool,
    /// Window title (OSC 0/2), which alacritty keeps to itself.
    title: RwLock<Option<String>>,
}

impl Shared {
    fn reply(&self, bytes: &[u8]) {
        if self.answers_queries.load(Ordering::Relaxed) {
            self.write_pty(bytes);
        }
    }

    fn write_pty(&self, bytes: &[u8]) {
        if let Some(w) = self.writer.lock().as_mut() {
            let _ = w.write_all(bytes).and_then(|_| w.flush());
        }
    }

    fn observe(&self, f: impl FnOnce(&mut dyn SessionObserver)) {
        if let Some(o) = self.observer.lock().as_deref_mut() {
            f(o);
        }
    }

    fn wake(&self) {
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            let _ = self.events.send(TerminalEvent::Wakeup);
        }
    }
}

/// Bridges alacritty's callbacks to [`Shared`].
#[derive(Clone)]
pub struct Listener(Arc<Shared>);

impl EventListener for Listener {
    fn send_event(&self, event: VtEvent) {
        let shared = &self.0;
        match event {
            VtEvent::PtyWrite(text) => shared.reply(text.as_bytes()),
            VtEvent::Title(title) => {
                shared.observe(|o| o.on_title(&title));
                *shared.title.write() = Some(title.clone());
                let _ = shared.events.send(TerminalEvent::Title(title));
            }
            VtEvent::ResetTitle => {
                *shared.title.write() = None;
                let _ = shared.events.send(TerminalEvent::ResetTitle);
            }
            VtEvent::Bell => {
                shared.observe(|o| o.on_bell());
                let _ = shared.events.send(TerminalEvent::Bell);
            }
            VtEvent::ClipboardStore(_, text) => {
                let _ = shared.events.send(TerminalEvent::ClipboardStore(text));
            }
            VtEvent::ColorRequest(index, format) => {
                let palette = shared.palette.read();
                let c = match index {
                    256 => palette.foreground,
                    257 => palette.background,
                    258 => palette.cursor,
                    i if i < 16 => palette.ansi()[i],
                    _ => palette.foreground,
                };
                let rgb = Rgb { r: (c.r * 255.0) as u8, g: (c.g * 255.0) as u8, b: (c.b * 255.0) as u8 };
                shared.reply(format(rgb).as_bytes());
            }
            VtEvent::TextAreaSizeRequest(format) => {
                let size = *shared.size.read();
                shared.reply(format(size.window()).as_bytes());
            }
            _ => {}
        }
    }
}

/// Options for creating a [`Terminal`].
pub struct TerminalOptions {
    pub size: GridSize,
    pub scrollback: usize,
    pub palette: TerminalPalette,
    /// `TERM` for the child.
    pub term_env: String,
    pub observer: Option<Box<dyn SessionObserver>>,
    /// Bytes fed into the grid before the child starts (restored history).
    pub prelude: Option<Vec<u8>>,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self {
            size: GridSize::default(),
            scrollback: 20_000,
            palette: TerminalPalette::default(),
            term_env: "xterm-256color".into(),
            observer: None,
            prelude: None,
        }
    }
}

struct PtyHandle {
    /// Locked so a [`Terminal`] can be shared between threads (a server
    /// writes input on one and resizes or kills from others).
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
    /// The shell is a WSL launcher `bash.exe`, whose programs run in the WSL
    /// VM where no process snapshot sees them.
    #[cfg(windows)]
    wsl_launcher: bool,
}

/// A terminal session. Dropping it kills the child process.
pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    shared: Arc<Shared>,
    events: Receiver<TerminalEvent>,
    pty: Option<PtyHandle>,
    external: Option<Arc<dyn ExternalIo>>,
    /// The size the view last asked for, when the far end sizes the grid.
    wanted: Mutex<Option<GridSize>>,
    exited: Arc<AtomicBool>,
    /// Parser for [`Self::feed`] (kept so sequences may span calls).
    feed_parser: Mutex<OutputParser>,
    /// Active find-in-scrollback pattern.
    search: Mutex<Option<RegexSearch>>,
    /// URL detector, built on first hover.
    urls: Mutex<Option<RegexSearch>>,
}

impl Terminal {
    fn build(opts: &mut TerminalOptions) -> (Arc<FairMutex<Term<Listener>>>, Arc<Shared>, Receiver<TerminalEvent>) {
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared {
            writer: Arc::new(Mutex::new(None)),
            events: tx,
            observer: Mutex::new(opts.observer.take()),
            palette: RwLock::new(opts.palette),
            size: RwLock::new(opts.size),
            wake_pending: AtomicBool::new(false),
            integrated: AtomicBool::new(false),
            bytes_out: AtomicU64::new(0),
            answers_queries: AtomicBool::new(true),
            title: RwLock::new(None),
        });
        let config = TermConfig {
            scrolling_history: opts.scrollback,
            semantic_escape_chars: WORD_SEPARATORS.to_owned(),
            ..TermConfig::default()
        };
        let term = Term::new(config, &opts.size, Listener(shared.clone()));
        (Arc::new(FairMutex::new(term)), shared, rx)
    }

    /// A terminal with no process attached; feed it bytes with [`Self::feed`].
    /// Used to view recorded sessions.
    pub fn detached(mut opts: TerminalOptions) -> Self {
        let (term, shared, events) = Self::build(&mut opts);
        let this = Self {
            term,
            shared,
            events,
            pty: None,
            external: None,
            wanted: Mutex::new(None),
            exited: Arc::new(AtomicBool::new(true)),
            feed_parser: Mutex::new(OutputParser::default()),
            search: Mutex::new(None),
            urls: Mutex::new(None),
        };
        if let Some(prelude) = opts.prelude.take() {
            this.feed(&prelude);
        }
        this
    }

    /// A terminal fed by an external byte source instead of a PTY: output
    /// goes in through the returned [`ExternalFeed`], input and resizes go
    /// out through `io`. Parsing, OSC scanning and the observer (history
    /// recording) work exactly as for a PTY.
    pub fn external(mut opts: TerminalOptions, io: Arc<dyn ExternalIo>) -> anyhow::Result<(Self, ExternalFeed)> {
        let (term, shared, events) = Self::build(&mut opts);
        shared.answers_queries.store(false, Ordering::Relaxed);
        if let Some(prelude) = opts.prelude.take() {
            OutputParser::default().advance(&mut *term.lock(), &prelude, |_| {});
        }
        *shared.writer.lock() = Some(Box::new(ExternalWriter(io.clone())));

        let (tx, rx) = unbounded();
        let exited = Arc::new(AtomicBool::new(false));
        {
            let term = term.clone();
            let shared = shared.clone();
            let exited = exited.clone();
            std::thread::Builder::new().name("redshell-external".into()).spawn(move || {
                external_loop(&rx, &term, &shared);
                exited.store(true, Ordering::Release);
                shared.observe(|o| o.on_exit(None));
                let _ = shared.events.send(TerminalEvent::Exited(None));
            })?;
        }
        let this = Self {
            term,
            shared,
            events,
            pty: None,
            external: Some(io),
            wanted: Mutex::new(None),
            exited,
            feed_parser: Mutex::new(OutputParser::default()),
            search: Mutex::new(None),
            urls: Mutex::new(None),
        };
        Ok((this, ExternalFeed(tx)))
    }

    /// `true` for terminals created with [`Self::external`].
    pub fn is_external(&self) -> bool {
        self.external.is_some()
    }

    /// Spawns `spec` in a new PTY.
    pub fn spawn(spec: &CommandSpec, mut opts: TerminalOptions) -> anyhow::Result<Self> {
        let (term, shared, events) = Self::build(&mut opts);

        if let Some(prelude) = opts.prelude.take() {
            OutputParser::default().advance(&mut *term.lock(), &prelude, |_| {});
        }

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(opts.size.pty()).context("failed to open a pseudo terminal")?;

        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        if let Some(cwd) = spec.cwd.as_ref().filter(|p| p.is_dir()) {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", &opts.term_env);
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "RedShell");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        let mut child =
            pair.slave.spawn_command(cmd).with_context(|| format!("failed to start `{}`", spec.display()))?;
        drop(pair.slave);

        let pid = child.process_id();
        let killer = child.clone_killer();
        let reader = pair.master.try_clone_reader()?;
        *shared.writer.lock() = Some(pair.master.take_writer()?);

        let exited = Arc::new(AtomicBool::new(false));
        {
            let term = term.clone();
            let shared = shared.clone();
            let exited = exited.clone();
            std::thread::Builder::new().name("redshell-pty".into()).spawn(move || {
                io_loop(reader, &term, &shared);
                let code = child.wait().ok().map(|s| crate::exit_status::exit_code(&s));
                exited.store(true, Ordering::Release);
                shared.observe(|o| o.on_exit(code));
                let _ = shared.events.send(TerminalEvent::Exited(code));
            })?;
        }

        Ok(Self {
            term,
            shared,
            events,
            pty: Some(PtyHandle {
                master: Mutex::new(pair.master),
                killer: Mutex::new(killer),
                pid,
                #[cfg(windows)]
                wsl_launcher: redshell_core::shell::is_wsl_launcher(&spec.program),
            }),
            external: None,
            wanted: Mutex::new(None),
            exited,
            feed_parser: Mutex::new(OutputParser::default()),
            search: Mutex::new(None),
            urls: Mutex::new(None),
        })
    }

    /// Event stream for the UI. Call [`Self::ack_wakeup`] after handling
    /// [`TerminalEvent::Wakeup`].
    pub fn events(&self) -> &Receiver<TerminalEvent> {
        &self.events
    }

    pub fn ack_wakeup(&self) {
        self.shared.wake_pending.store(false, Ordering::Release);
    }

    /// Parses bytes as if the child had written them (shell integration
    /// marks are applied; observer callbacks are not invoked).
    pub fn feed(&self, bytes: &[u8]) {
        self.feed_parser.lock().advance(&mut *self.term.lock(), bytes, |_| {});
        self.shared.wake();
    }

    /// Sends raw bytes to the child. Typing snaps the view back to the bottom.
    pub fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            term.selection = None;
        }
        self.shared.write_pty(bytes);
        self.shared.observe(|o| o.on_input(bytes));
    }

    pub fn paste(&self, text: &str) {
        let bytes = encode_paste(text, self.input_modes());
        self.write(&bytes);
    }

    /// The mouse reporting the program has enabled, if any.
    pub fn mouse_protocol(&self) -> Option<MouseProtocol> {
        MouseProtocol::from_mode(self.mode())
    }

    /// Sends a mouse event in the program's protocol; events it did not ask
    /// for are dropped. Unlike [`Self::write`], the selection and scroll
    /// position stay put and nothing is recorded as typed input.
    pub fn report_mouse(&self, report: MouseReport) {
        if let Some(bytes) = self.mouse_protocol().and_then(|p| p.encode(&report)) {
            self.shared.write_pty(&bytes);
        }
    }

    pub fn input_modes(&self) -> InputModes {
        let term = self.term.lock();
        let mode = term.mode();
        InputModes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn size(&self) -> GridSize {
        *self.shared.size.read()
    }

    /// Resizes the grid to the view's size; when the far end sizes it (see
    /// [`ExternalIo::sizes_grid`]), only tells the far end the view's size.
    pub fn resize(&self, size: GridSize) {
        if size.cols == 0 || size.rows == 0 {
            return;
        }
        if let Some(io) = self.external.as_ref().filter(|io| io.sizes_grid()) {
            let mut wanted = self.wanted.lock();
            if *wanted != Some(size) {
                *wanted = Some(size);
                io.resize(size);
            }
            return;
        }
        if *self.shared.size.read() == size {
            return;
        }
        *self.shared.size.write() = size;
        resize_keeping_top(&mut self.term.lock(), size);
        if let Some(pty) = &self.pty {
            let _ = pty.master.lock().resize(size.pty());
        }
        if let Some(io) = &self.external {
            io.resize(size);
        }
        self.shared.observe(|o| o.on_resize(size.cols, size.rows));
    }

    pub fn set_palette(&self, palette: TerminalPalette) {
        *self.shared.palette.write() = palette;
        self.shared.wake();
    }

    pub fn snapshot(&self, opts: SnapshotOptions) -> Snapshot {
        let palette = *self.shared.palette.read();
        let mut search = self.search.lock();
        build_snapshot(&self.term.lock(), &palette, opts, search.as_mut())
    }

    /// The screen, up to `scrollback` lines of history and the modes, as
    /// bytes that redraw them in a fresh terminal (see [`Replay`]).
    pub fn replay(&self, scrollback: usize) -> Replay {
        let term = self.term.lock();
        let offset = self.shared.bytes_out.load(Ordering::Acquire);
        build_replay(&term, self.shared.title.read().as_deref(), scrollback, offset)
    }

    /// The window title the program set, if any.
    pub fn title(&self) -> Option<String> {
        self.shared.title.read().clone()
    }

    /// The last line on screen, up to the cursor, that holds text.
    pub fn last_line(&self) -> Option<String> {
        let term = self.term.lock();
        let cursor = term.grid().cursor.point.line;
        (0..=cursor.0).rev().map(|l| Self::line_text(&term, Line(l))).find(|text| !text.trim().is_empty())
    }

    #[cfg(test)]
    pub(crate) fn with_term<R>(&self, f: impl FnOnce(&Term<Listener>) -> R) -> R {
        f(&self.term.lock())
    }

    // ----- find -------------------------------------------------------------

    /// Sets the find pattern and focuses the nearest match (keeping the
    /// current one while it still matches). An empty query ends the search.
    /// Errors describe an invalid regular expression.
    pub fn search(&self, query: &SearchQuery) -> Result<SearchStatus, String> {
        if query.text.is_empty() {
            self.end_search();
            return Ok(SearchStatus::default());
        }
        let regex = query.compile()?;
        *self.search.lock() = Some(regex);
        Ok(self.search_step(SearchDirection::Refine))
    }

    /// Focuses the next match towards older or newer output (wrapping).
    pub fn search_step(&self, dir: SearchDirection) -> SearchStatus {
        let mut guard = self.search.lock();
        let Some(regex) = guard.as_mut() else { return SearchStatus::default() };
        let mut term = self.term.lock();
        let status = match search::step(&mut term, regex, dir) {
            Some(_) => search::status(&term, regex),
            None => {
                term.selection = None;
                SearchStatus::default()
            }
        };
        drop(term);
        self.shared.wake();
        status
    }

    /// Stops highlighting matches; the focused match stays selected.
    pub fn end_search(&self) {
        if self.search.lock().take().is_some() {
            self.shared.wake();
        }
    }

    // ----- scrolling --------------------------------------------------------

    pub fn scroll_lines(&self, delta: i32) {
        self.term.lock().scroll_display(Scroll::Delta(delta));
        self.shared.wake();
    }

    pub fn scroll_page(&self, up: bool) {
        self.term.lock().scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
        self.shared.wake();
    }

    pub fn scroll_to(&self, top: bool) {
        self.term.lock().scroll_display(if top { Scroll::Top } else { Scroll::Bottom });
        self.shared.wake();
    }

    /// Scrolls so the previous (`up`) or next shell prompt (OSC 133;A) sits
    /// at the top of the viewport. Returns `false` when there is none.
    pub fn jump_to_prompt(&self, up: bool) -> bool {
        let mut term = self.term.lock();
        let top = Line(-(term.grid().display_offset() as i32));
        let prompts = prompt_lines(&term);
        let target =
            if up { prompts.into_iter().rev().find(|&l| l < top) } else { prompts.into_iter().find(|&l| l > top) };
        let Some(target) = target else {
            if !up && term.grid().display_offset() != 0 {
                // Past the last prompt: return to the live screen.
                term.scroll_display(Scroll::Bottom);
                drop(term);
                self.shared.wake();
                return true;
            }
            return false;
        };
        term.scroll_display(Scroll::Delta(top.0 - target.0));
        drop(term);
        self.shared.wake();
        true
    }

    /// Number of prompt marks in the scrollback and screen.
    pub fn prompt_count(&self) -> usize {
        prompt_lines(&self.term.lock()).len()
    }

    // ----- selection --------------------------------------------------------

    fn grid_point(term: &Term<Listener>, line: usize, col: usize) -> Point {
        let offset = term.grid().display_offset() as i32;
        let col = col.min(term.columns().saturating_sub(1));
        Point::new(Line(line as i32 - offset), Column(col))
    }

    /// `clicks`: 1 = character, 2 = word, 3 = line selection.
    pub fn start_selection(&self, line: usize, col: usize, right_half: bool, clicks: u8) {
        let mut term = self.term.lock();
        let point = Self::grid_point(&term, line, col);
        let ty = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let side = if right_half { Side::Right } else { Side::Left };
        term.selection = Some(Selection::new(ty, point, side));
        drop(term);
        self.shared.wake();
    }

    pub fn update_selection(&self, line: usize, col: usize, right_half: bool) {
        let mut term = self.term.lock();
        let point = Self::grid_point(&term, line, col);
        if let Some(sel) = term.selection.as_mut() {
            sel.update(point, if right_half { Side::Right } else { Side::Left });
        }
        drop(term);
        self.shared.wake();
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
        self.shared.wake();
    }

    pub fn select_all(&self) {
        let mut term = self.term.lock();
        let top = Point::new(term.topmost_line(), Column(0));
        let bottom = Point::new(term.bottommost_line(), term.last_column());
        let mut sel = Selection::new(SelectionType::Simple, top, Side::Left);
        sel.update(bottom, Side::Right);
        term.selection = Some(sel);
        drop(term);
        self.shared.wake();
    }

    /// Selected text with trailing blanks removed from every line (apps
    /// that paint backgrounds fill rows with spaces).
    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().map(|s| trim_line_ends(&s)).filter(|s| !s.is_empty())
    }

    /// The OSC 8 hyperlink or detected URL at a viewport cell.
    pub fn link_at(&self, line: usize, col: usize) -> Option<Link> {
        let term = self.term.lock();
        let point = Self::grid_point(&term, line, col);
        let mut urls = self.urls.lock();
        links::link_at(&term, point, urls.get_or_insert_with(links::url_regex))
    }

    // ----- text extraction --------------------------------------------------

    /// Text of one grid line (negative = scrollback).
    fn line_text(term: &Term<Listener>, line: Line) -> String {
        let mut s = row_text(term, line, 0, term.columns());
        let trimmed = s.trim_end().len();
        s.truncate(trimmed);
        s
    }

    /// Whole scrollback + screen as plain text.
    pub fn plain_text(&self) -> String {
        let term = self.term.lock();
        let mut out = String::new();
        let mut line = term.topmost_line();
        while line <= term.bottommost_line() {
            out.push_str(&Self::line_text(&term, line));
            out.push('\n');
            line += 1;
        }
        out.trim_end().to_owned()
    }

    /// Best-effort capture of the command on the cursor line, called by the
    /// UI when Enter is pressed. Skipped when OSC 133 integration reports
    /// commands precisely, or inside full-screen programs.
    pub fn capture_submitted_command(&self) -> Option<String> {
        if self.shared.integrated.load(Ordering::Acquire) {
            return None;
        }
        let term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let line = term.grid().cursor.point.line;
        let text = Self::line_text(&term, line);
        drop(term);
        let cmd = strip_prompt(&text)?;
        self.shared.observe(|o| o.on_command(&cmd));
        Some(cmd)
    }

    /// Erases the scrollback (like `clear && printf '\e[3J'`).
    pub fn clear_scrollback(&self) {
        self.term.lock().grid_mut().clear_history();
        self.shared.wake();
    }

    // ----- process state ----------------------------------------------------

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pty.as_ref().and_then(|p| p.pid)
    }

    /// `true` when a program other than the shell runs: on Unix the PTY's
    /// foreground process group is not the shell's, on Windows the shell
    /// has child processes. When that cannot be told, this reports `true` to
    /// stay on the safe side: the OS gives no answer, or the shell is a
    /// client whose programs run elsewhere (`wsl.exe`, the WSL launcher
    /// `bash.exe`, `ssh.exe`), so a WSL tab always counts as busy.
    pub fn has_foreground_job(&self) -> bool {
        if self.is_exited() {
            return false;
        }
        #[cfg(unix)]
        {
            if let Some(pty) = &self.pty
                && let (Some(leader), Some(pid)) = (pty.master.lock().process_group_leader(), pty.pid)
            {
                return leader as u32 != pid;
            }
            true
        }
        #[cfg(windows)]
        {
            if self.pty.as_ref().is_some_and(|p| p.wsl_launcher) {
                return true;
            }
            match (self.pid(), crate::process_tree::snapshot()) {
                (Some(pid), Ok(processes)) => crate::process_tree::has_child_program(pid, &processes),
                _ => true,
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            true
        }
    }

    /// Current working directory of the shell, when the OS can tell us.
    pub fn process_cwd(&self) -> Option<std::path::PathBuf> {
        let pid = self.pid()?;
        #[cfg(target_os = "linux")]
        {
            std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            None
        }
    }

    /// Output bytes read from the program so far. The count moves together
    /// with the grid, so it marks where a [`Replay`] leaves off: output
    /// reported to the observer ends at this offset after each chunk.
    pub fn bytes_received(&self) -> u64 {
        self.shared.bytes_out.load(Ordering::Relaxed)
    }

    pub fn kill(&self) {
        if let Some(pty) = self.pty.as_ref() {
            #[cfg(unix)]
            disable_eof(pty.master.lock().as_ref());
            let _ = pty.killer.lock().kill();
        }
        if let Some(io) = self.external.as_ref() {
            io.close();
        }
        *self.shared.writer.lock() = None;
    }
}

/// Turns off the PTY's end-of-file character before the writer is dropped.
///
/// portable-pty's writer types a newline and EOF into the terminal when it is
/// dropped. A program that still reads in raw mode takes those as keys: a
/// tmux client forwards Enter and Ctrl+D to the shell inside tmux, which
/// logs out and can take the whole tmux session down with it.
#[cfg(unix)]
fn disable_eof(master: &(dyn MasterPty + Send)) {
    let Some(fd) = master.as_raw_fd() else { return };
    // SAFETY: `fd` is this terminal's open PTY master and `termios` is plain
    // data that `tcgetattr` fills in before it is used.
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut termios) == 0 {
            termios.c_cc[libc::VEOF] = 0;
            libc::tcsetattr(fd, libc::TCSANOW, &termios);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if !self.is_exited() {
            self.kill();
        }
    }
}

/// Reads child output until EOF, feeding the parser and the observer.
fn io_loop(mut reader: Box<dyn Read + Send>, term: &FairMutex<Term<Listener>>, shared: &Shared) {
    let mut parser = OutputParser::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        ingest(&mut parser, &buf[..n], term, shared);
    }
}

/// Applies what is fed to an external terminal until every feed is gone.
fn external_loop(feed: &Receiver<Feed>, term: &FairMutex<Term<Listener>>, shared: &Shared) {
    let mut parser = OutputParser::default();
    for item in feed.iter() {
        match item {
            Feed::Output(bytes) => ingest(&mut parser, &bytes, term, shared),
            Feed::Resize(cols, rows) => resize_to(cols, rows, &mut term.lock(), shared),
            Feed::Reset(cols, rows) => {
                parser = OutputParser::default();
                let mut grid = term.lock();
                resize_to(cols, rows, &mut grid, shared);
                // RIS: a fresh screen and modes, and no scrollback.
                parser.advance(&mut grid, b"\x1bc", |_| {});
                drop(grid);
                shared.wake();
            }
        }
    }
}

/// Gives an external grid the far end's size, keeping the cell metrics.
fn resize_to(cols: u16, rows: u16, term: &mut Term<Listener>, shared: &Shared) {
    if cols == 0 || rows == 0 {
        return;
    }
    let size = {
        let mut current = shared.size.write();
        *current = GridSize { cols, rows, ..*current };
        *current
    };
    resize_keeping_top(term, size);
    shared.observe(|o| o.on_resize(cols, rows));
    shared.wake();
}

/// Parses one chunk of program output into the grid, reporting what the
/// observer and the view need.
fn ingest(parser: &mut OutputParser, chunk: &[u8], term: &FairMutex<Term<Listener>>, shared: &Shared) {
    let mut grid = term.lock();
    let alt_before = grid.mode().contains(TermMode::ALT_SCREEN);
    parser.advance(&mut grid, chunk, |event| match event {
        Parsed::Cwd(cwd) => {
            shared.observe(|o| o.on_cwd(&cwd));
            let _ = shared.events.send(TerminalEvent::Cwd(cwd));
        }
        Parsed::PromptStart => shared.integrated.store(true, Ordering::Release),
        Parsed::Command(text) => shared.observe(|o| o.on_command(&text)),
        Parsed::CommandFinished(code) => {
            let _ = shared.events.send(TerminalEvent::CommandFinished(code));
        }
        Parsed::Notify { title, body } => shared.observe(|o| o.on_notification(title.as_deref(), &body)),
    });
    // Counted under the lock, so a replay's offset matches its grid.
    shared.bytes_out.fetch_add(chunk.len() as u64, Ordering::Release);
    let alt_after = grid.mode().contains(TermMode::ALT_SCREEN);
    drop(grid);
    shared.observe(|o| o.on_output(chunk));
    if alt_after != alt_before {
        shared.observe(|o| o.on_alt_screen(alt_after));
    }
    shared.wake();
}

fn trim_line_ends(text: &str) -> String {
    let mut out: String = text.split('\n').map(str::trim_end).collect::<Vec<_>>().join("\n");
    if text.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Resizes the grid. When narrower columns re-wrap lines above the cursor,
/// alacritty keeps the cursor row fixed and pushes the extra rows into the
/// scrollback, so the top of a half-empty screen (e.g. a long command line
/// after splitting a pane) seems to vanish. Those rows are pulled back while
/// there are blank rows below the cursor to make room.
fn resize_keeping_top<T: EventListener>(term: &mut Term<T>, size: GridSize) {
    let history = term.history_size();
    let narrower = size.cols < term.columns() as u16;
    term.resize(size);
    if !narrower || term.mode().contains(TermMode::ALT_SCREEN) {
        return;
    }
    let pushed = term.history_size().saturating_sub(history);
    let cursor = term.grid().cursor.point.line.0.max(0) as usize;
    let rows = term.screen_lines();
    let blank_below = (cursor + 1..rows).rev().take_while(|&l| term.grid()[Line(l as i32)].is_clear()).count();
    let restore = pushed.min(blank_below) as u16;
    if restore > 0 {
        // Dropping blank bottom rows and growing back takes rows from history.
        term.resize(GridSize { rows: size.rows - restore, ..size });
        term.resize(size);
    }
}

/// Removes a typical shell prompt from the start of a line.
pub fn strip_prompt(line: &str) -> Option<String> {
    const MARKERS: [&str; 7] = ["$ ", "# ", "% ", "> ", "❯ ", "➜ ", "λ "];
    let cut = MARKERS.iter().filter_map(|m| line.rfind(m).map(|i| i + m.len())).max().unwrap_or(0);
    let cmd = line[cut..].trim();
    (!cmd.is_empty()).then(|| cmd.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::CursorShape;

    fn opts() -> TerminalOptions {
        TerminalOptions { size: GridSize { cols: 20, rows: 5, cell_width: 8, cell_height: 16 }, ..Default::default() }
    }

    #[test]
    fn detached_feed_and_snapshot() {
        let t = Terminal::detached(opts());
        t.feed(b"hello \x1b[31mred\x1b[0m");
        let snap = t.snapshot(SnapshotOptions { cursor_visible: true, focused: true, ..Default::default() });
        let first: String = snap.lines[0].iter().map(|s| s.text.as_str()).collect();
        assert_eq!(first, "hellored");
        assert_eq!(snap.lines[0].len(), 2, "style change splits segments");
        let cursor = snap.cursor.unwrap();
        assert_eq!((cursor.line, cursor.col, cursor.shape), (0, 9, CursorShape::Block));
    }

    #[test]
    fn plain_text_includes_scrollback() {
        let t = Terminal::detached(opts());
        for i in 0..10 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        t.feed("日本語\r\n".as_bytes());
        let text = t.plain_text();
        assert!(text.ends_with("\n日本語"));
        assert!(text.starts_with("line0"));
        assert!(text.contains("line9"));
    }

    #[test]
    fn copy_trims_line_ends_and_words_span_urls() {
        let t = Terminal::detached(opts());
        t.feed(b"\x1b[44mab   \x1b[0m\r\ncd  \r\nx (a.rs:12) y");
        t.start_selection(0, 0, false, 1);
        t.update_selection(1, 19, true);
        assert_eq!(t.selection_text().as_deref(), Some("ab\ncd"));
        t.start_selection(2, 5, false, 2);
        assert_eq!(t.selection_text().as_deref(), Some("a.rs:12"));
        assert_eq!(trim_line_ends("a \nb\t\n"), "a\nb\n");
    }

    #[test]
    fn osc52_copy_and_bracketed_paste_mode() {
        let t = Terminal::detached(opts());
        t.feed(b"\x1b]52;c;aGVsbG8gd29ybGQ=\x07");
        let events: Vec<_> = t.events().try_iter().collect();
        assert!(events.contains(&TerminalEvent::ClipboardStore("hello world".into())), "{events:?}");
        // Reading the clipboard back (OSC 52 query) is not allowed.
        t.feed(b"\x1b]52;c;?\x07");
        assert!(!t.events().try_iter().any(|e| matches!(e, TerminalEvent::ClipboardStore(_))));

        assert!(!t.input_modes().bracketed_paste);
        t.feed(b"\x1b[?2004h");
        assert!(t.input_modes().bracketed_paste);
        assert_eq!(encode_paste("a\nb\x1b[201~", t.input_modes()), b"\x1b[200~a\rb\x1b[201~");
    }

    #[test]
    fn terminals_can_be_shared_between_threads() {
        fn shareable<T: Send + Sync>() {}
        shareable::<Terminal>();
    }

    #[test]
    fn prompt_stripping() {
        assert_eq!(strip_prompt("user@box:~$ ls -la").as_deref(), Some("ls -la"));
        assert_eq!(strip_prompt("❯ cargo build").as_deref(), Some("cargo build"));
        assert_eq!(strip_prompt("$ "), None);
    }

    #[derive(Default)]
    struct Recorder {
        input: Mutex<Vec<u8>>,
        sizes: Mutex<Vec<(u16, u16)>>,
        closed: AtomicBool,
    }

    impl ExternalIo for Recorder {
        fn write(&self, bytes: &[u8]) {
            self.input.lock().extend_from_slice(bytes);
        }
        fn resize(&self, size: GridSize) {
            self.sizes.lock().push((size.cols, size.rows));
        }
        fn close(&self) {
            self.closed.store(true, Ordering::Release);
        }
    }

    #[derive(Clone, Default)]
    struct SeenOutput(Arc<Mutex<Vec<u8>>>);

    impl SessionObserver for SeenOutput {
        fn on_output(&mut self, bytes: &[u8]) {
            self.0.lock().extend_from_slice(bytes);
        }
    }

    fn wait_for(t: &Terminal, what: impl Fn(&TerminalEvent) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(ev) = t.events().recv_timeout(std::time::Duration::from_millis(50))
                && what(&ev)
            {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "event not received");
        }
    }

    #[test]
    fn external_terminal_round_trip() {
        let io = Arc::new(Recorder::default());
        let seen = SeenOutput::default();
        let (t, feed) =
            Terminal::external(TerminalOptions { observer: Some(Box::new(seen.clone())), ..opts() }, io.clone())
                .unwrap();
        assert!(t.is_external() && !t.is_exited());

        // Output: parsed into the grid and reported to the observer.
        assert!(feed.feed(b"remote \x1b[32mok\x1b[0m\r\n"));
        wait_for(&t, |ev| *ev == TerminalEvent::Wakeup);
        t.ack_wakeup();
        assert!(t.plain_text().starts_with("remote ok"));
        assert_eq!(seen.0.lock().as_slice(), b"remote \x1b[32mok\x1b[0m\r\n");

        // Input and resizes go to the sink.
        t.write(b"ls\r");
        t.paste("x");
        assert_eq!(io.input.lock().as_slice(), b"ls\rx");
        t.resize(GridSize { cols: 40, rows: 10, cell_width: 8, cell_height: 16 });
        assert_eq!(io.sizes.lock().as_slice(), [(40, 10)]);

        // Queries are answered by the far end, not by us.
        feed.feed(b"\x1b[c");
        wait_for(&t, |ev| *ev == TerminalEvent::Wakeup);
        assert_eq!(io.input.lock().as_slice(), b"ls\rx");

        // Dropping the feed ends the session.
        drop(feed);
        wait_for(&t, |ev| matches!(ev, TerminalEvent::Exited(None)));
        assert!(t.is_exited());
    }

    /// A far end that sizes the grid, like a server session other clients share.
    #[derive(Default)]
    struct ServerIo(Recorder);

    impl ExternalIo for ServerIo {
        fn write(&self, bytes: &[u8]) {
            self.0.write(bytes);
        }
        fn resize(&self, size: GridSize) {
            self.0.resize(size);
        }
        fn sizes_grid(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_far_end_that_sizes_the_grid_resets_and_resizes_it_in_order() {
        let io = Arc::new(ServerIo::default());
        let (t, feed) = Terminal::external(opts(), io.clone()).unwrap();
        let size = |t: &Terminal| (t.size().cols, t.size().rows);

        // The view's size is only a wish, said once.
        let view = GridSize { cols: 120, rows: 40, cell_width: 8, cell_height: 16 };
        t.resize(view);
        t.resize(view);
        assert_eq!(io.0.sizes.lock().as_slice(), [(120, 40)]);

        // A redraw starts from a reset grid of the far end's size.
        feed.feed(b"before the snapshot\r\n");
        feed.reset(40, 10);
        feed.feed(b"snapshot");
        feed.resize(60, 12);
        feed.feed(b" live");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !t.plain_text().contains("live") {
            assert!(std::time::Instant::now() < deadline, "{}", t.plain_text());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(size(&t), (60, 12));
        assert!(!t.plain_text().contains("before"), "{}", t.plain_text());
        assert!(t.plain_text().starts_with("snapshot live"));
        assert_eq!(io.0.sizes.lock().len(), 1, "the far end's sizes are not echoed back");
    }

    #[test]
    fn external_kill_closes_io() {
        let io = Arc::new(Recorder::default());
        let (t, feed) = Terminal::external(opts(), io.clone()).unwrap();
        t.kill();
        assert!(io.closed.load(Ordering::Acquire));
        t.write(b"ignored");
        assert!(io.input.lock().is_empty());
        drop(feed);
    }

    #[test]
    fn find_highlights_and_focuses_matches() {
        let t = Terminal::detached(opts());
        t.feed(b"alpha beta\r\nBETA gamma\r\nbetamax\r\n");
        let status = t.search(&SearchQuery::literal("beta")).unwrap();
        assert_eq!(status, SearchStatus { current: 3, total: 3 });
        let snap = t.snapshot(SnapshotOptions::default());
        let spans: Vec<_> = snap.matches.iter().map(|m| (m.line, m.col_start, m.col_end, m.current)).collect();
        assert_eq!(spans, vec![(0, 6, 10, false), (1, 0, 4, false), (2, 0, 4, true)]);
        assert_eq!(t.search_step(SearchDirection::Older).current, 2);
        assert_eq!(t.selection_text().as_deref(), Some("BETA"));
        assert!(t.search(&SearchQuery { text: "[".into(), case_sensitive: false, regex: true }).is_err());
        t.end_search();
        assert!(t.snapshot(SnapshotOptions::default()).matches.is_empty());
        assert_eq!(t.search(&SearchQuery::literal("zzz")).unwrap(), SearchStatus::default());
    }

    #[test]
    fn find_counts_large_scrollback_quickly() {
        let t = Terminal::detached(TerminalOptions {
            size: GridSize { cols: 120, rows: 40, cell_width: 8, cell_height: 16 },
            ..Default::default()
        });
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str(&format!("{i:05} lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod\r\n"));
        }
        t.feed(text.as_bytes());
        let started = std::time::Instant::now();
        let status = t.search(&SearchQuery::literal("1234 lorem")).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(status.total, 2); // 01234 and 11234
        eprintln!("search over 20k lines took {elapsed:?}");
    }

    #[test]
    fn narrowing_keeps_wrapped_lines_on_screen() {
        let g = |cols, rows| GridSize { cols, rows, cell_width: 8, cell_height: 16 };
        let t = Terminal::detached(TerminalOptions { size: g(120, 20), ..Default::default() });
        let x = "x".repeat(90);
        t.feed(format!("$ echo START-{x}-END --all\r\nSTART-{x}-END --all\r\n$ ").as_bytes());
        t.resize(g(40, 20));
        let snap = t.snapshot(SnapshotOptions::default());
        let top: String = snap.lines[0].iter().map(|s| s.text.as_str()).collect();
        assert!(top.starts_with("$echo"), "{top:?}");
        assert_eq!(snap.history_size, 0);
        assert_eq!(snap.cursor_pos, Some((6, 2)));
        assert!(t.plain_text().starts_with("$ echo START-"));

        // A full screen still scrolls into the history as before.
        let t = Terminal::detached(TerminalOptions { size: g(120, 3), ..Default::default() });
        t.feed(format!("$ echo {x}\r\nok\r\n$ ").as_bytes());
        t.resize(g(40, 3));
        assert!(t.plain_text().starts_with("$ echo xxx"));
        assert_eq!(t.snapshot(SnapshotOptions::default()).cursor_pos, Some((2, 2)));
    }

    #[test]
    fn jump_between_prompts() {
        let t = Terminal::detached(opts());
        for i in 0..4 {
            t.feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07c{i}\r\n1\r\n2\r\n3\r\n").as_bytes());
        }
        assert_eq!(t.prompt_count(), 4);
        let top_text = |t: &Terminal| {
            let snap = t.snapshot(SnapshotOptions::default());
            snap.lines[0].iter().map(|s| s.text.as_str()).collect::<String>()
        };
        // The newest prompt is the viewport's top line, so "up" skips it.
        assert_eq!(top_text(&t), "$c3");
        assert!(t.jump_to_prompt(true));
        assert_eq!(top_text(&t), "$c2");
        assert!(t.jump_to_prompt(true));
        assert_eq!(top_text(&t), "$c1");
        assert!(t.jump_to_prompt(false));
        assert_eq!(top_text(&t), "$c2");
        assert!(t.jump_to_prompt(false));
        assert_eq!(top_text(&t), "$c3");
        assert_eq!(t.snapshot(SnapshotOptions::default()).display_offset, 0);
        assert!(!t.jump_to_prompt(false));
    }

    #[cfg(unix)]
    #[test]
    fn spawn_echo() {
        let spec = CommandSpec::new("/bin/sh").arg("-c").arg("printf 'hi-from-pty'");
        let t = Terminal::spawn(&spec, opts()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(TerminalEvent::Exited(code)) = t.events().recv_timeout(std::time::Duration::from_millis(100)) {
                assert_eq!(code, Some(0));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "child did not exit");
        }
        assert!(t.plain_text().contains("hi-from-pty"));
    }

    #[cfg(unix)]
    #[derive(Clone, Default)]
    struct Alerts(Arc<Mutex<Vec<String>>>);

    #[cfg(unix)]
    impl SessionObserver for Alerts {
        fn on_output(&mut self, _bytes: &[u8]) {}
        fn on_bell(&mut self) {
            self.0.lock().push("bell".into());
        }
        fn on_notification(&mut self, title: Option<&str>, body: &str) {
            self.0.lock().push(format!("{title:?}: {body}"));
        }
        fn on_alt_screen(&mut self, active: bool) {
            self.0.lock().push(format!("alt screen {active}"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn bell_and_notifications_reach_the_observer() {
        let alerts = Alerts::default();
        let spec = CommandSpec::new("/bin/sh").arg("-c").arg(r"printf '\033]777;notify;Agent;Done\007\a'");
        let t = Terminal::spawn(&spec, TerminalOptions { observer: Some(Box::new(alerts.clone())), ..opts() }).unwrap();
        wait_for(&t, |ev| matches!(ev, TerminalEvent::Exited(_)));
        assert_eq!(*alerts.0.lock(), ["Some(\"Agent\"): Done", "bell"]);
        assert_eq!(t.replay(0).offset, t.bytes_received());
    }

    #[cfg(unix)]
    #[test]
    fn alt_screen_switches_reach_the_observer() {
        let alerts = Alerts::default();
        let script = r"printf '\033[?1049h'; sleep 0.2; printf '\033[?1049l'";
        let spec = CommandSpec::new("/bin/sh").arg("-c").arg(script);
        let t = Terminal::spawn(&spec, TerminalOptions { observer: Some(Box::new(alerts.clone())), ..opts() }).unwrap();
        wait_for(&t, |ev| matches!(ev, TerminalEvent::Exited(_)));
        assert_eq!(*alerts.0.lock(), ["alt screen true", "alt screen false"]);
    }

    #[cfg(unix)]
    #[test]
    fn interrupted_program_exits_like_in_a_shell() {
        let t = Terminal::spawn(&CommandSpec::new("/bin/sh").arg("-c").arg("kill -INT $$"), opts()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(TerminalEvent::Exited(code)) = t.events().recv_timeout(std::time::Duration::from_millis(100)) {
                assert_eq!(code, Some(130));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "child did not exit");
        }
    }

    #[cfg(unix)]
    #[test]
    fn kill_types_nothing_into_the_program() {
        let out = std::env::temp_dir().join(format!("redshell-kill-{}", std::process::id()));
        // Like a tmux client: raw input, still reading when the PTY goes away.
        let script = format!("trap '' HUP; stty raw -echo; echo ready; exec cat > '{}'", out.display());
        let t = Terminal::spawn(&CommandSpec::new("/bin/sh").arg("-c").arg(script), opts()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !t.plain_text().contains("ready") {
            assert!(std::time::Instant::now() < deadline, "program did not start");
            let _ = t.events().recv_timeout(std::time::Duration::from_millis(50));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        t.kill();
        drop(t);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let typed = std::fs::read(&out).unwrap_or_default();
        let _ = std::fs::remove_file(&out);
        assert!(typed.is_empty(), "kill typed {typed:?}");
    }
}
