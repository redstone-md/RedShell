//! A terminal pane: owns one [`Terminal`], paints its grid and turns input
//! events into PTY bytes.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, FontFallbacks, FontStyle, FontWeight, Hsla, KeyDownEvent, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, SharedString, StrikethroughStyle, Subscription, Task, TextRun, UTF16Selection, UnderlineStyle,
    Window, canvas, div, fill, font, point, px, size,
};
use redshell_core::settings::{AppearanceSettings, CursorStyle};
use redshell_core::shell_integration::ShellIntegration;
use redshell_core::{LaunchKind, LaunchProfile, SessionId};
use redshell_terminal::{
    CursorShape, ExternalFeed, ExternalIo, GridSize, KeyMods, Link, MouseAction, MouseReport, SearchDirection,
    SearchQuery, Snapshot, SnapshotOptions, TermMode, Terminal, TerminalEvent, TerminalOptions, encode_key,
};
use redshell_theme::Rgba;
use redshell_ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, ThemeExt, ToastKind, alpha};

use crate::commands::{ZoomIn, ZoomOut};
use crate::editor::is_shell;
use crate::find_bar::{FindBar, FindEvent, FindStatus};
use crate::state::{AppState, Surfaces};

#[path = "image_paste.rs"]
mod image_paste;

/// How a pane should be created.
#[derive(Clone)]
pub struct LaunchRequest {
    pub profile: LaunchProfile,
    /// Reuse an existing history session id (restored tabs).
    pub session: Option<SessionId>,
    /// Scrollback replayed before the process starts.
    pub prelude: Option<Vec<u8>>,
    /// Viewer for a recorded session: no process is started.
    pub read_only: bool,
}

impl LaunchRequest {
    pub fn new(profile: LaunchProfile) -> Self {
        Self { profile, session: None, prelude: None, read_only: false }
    }
}

/// A pane whose program runs elsewhere (a tmux pane in control mode)
/// instead of in a local PTY.
pub struct ExternalBackend {
    pub io: std::sync::Arc<dyn ExternalIo>,
    /// Initial grid size (the far end's current size).
    pub size: Option<(u16, u16)>,
    /// Receives the output feed once the terminal exists.
    pub connect: Box<dyn FnOnce(ExternalFeed)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalViewEvent {
    TitleChanged,
    Exited(Option<i32>),
    Activity,
    Bell,
    CommandSubmitted(String),
    Focused,
    /// The user asked to close this pane (the exited banner's Close button).
    CloseRequested,
    /// The mouse asked to paste this text; the workspace applies the
    /// multi-line paste guard before it reaches the program.
    Paste(String),
    /// A notification for the user (title, details).
    Toast(ToastKind, String, Option<String>),
}

/// Cell metrics and placement of the last painted frame (shared between
/// the canvas and mouse handlers).
#[derive(Debug, Clone, Copy, Default)]
struct Layout {
    origin: Point<Pixels>,
    cell_width: Pixels,
    line_height: Pixels,
    cols: usize,
    rows: usize,
    /// Viewport cell of the cursor (IME candidate window anchor).
    cursor: Option<(usize, usize)>,
}

impl Layout {
    /// Viewport cell under `pos` plus whether it is in the right half.
    fn cell_at(&self, pos: Point<Pixels>) -> (usize, usize, bool) {
        if self.cell_width <= px(0.) || self.line_height <= px(0.) {
            return (0, 0, false);
        }
        let x = ((pos.x - self.origin.x) / self.cell_width).max(0.0);
        let y = ((pos.y - self.origin.y) / self.line_height).max(0.0);
        let col = (x.floor() as usize).min(self.cols.saturating_sub(1));
        let line = (y.floor() as usize).min(self.rows.saturating_sub(1));
        (line, col, x.fract() > 0.5)
    }
}

/// What the left button does from press to release, decided at the press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LeftDrag {
    #[default]
    Idle,
    /// Making a RedShell selection.
    Selecting,
    /// Reporting to a program that tracks the mouse.
    Reporting,
}

/// Font and colour settings captured for one frame.
#[derive(Clone)]
struct PaintStyle {
    font: Font,
    font_size: Pixels,
    line_height_mul: f32,
    /// Added to the font's advance to get the cell width.
    letter_spacing: Pixels,
    padding: Pixels,
    surfaces: Surfaces,
    /// The theme's terminal background, which the workspace paints under
    /// every pane.
    theme_bg: Rgba,
    dim: f32,
    snapshot: SnapshotOptions,
    selection_hint: Hsla,
    match_bg: Hsla,
    match_outline: Hsla,
    link: Hsla,
}

pub struct TerminalView {
    pub session: SessionId,
    pub profile: LaunchProfile,
    terminal: Option<Rc<Terminal>>,
    pub error: Option<String>,
    pub read_only: bool,
    title: Option<String>,
    pub custom_title: Option<String>,
    pub cwd: Option<String>,
    pub exited: Option<Option<i32>>,
    pub has_activity: bool,
    focus: FocusHandle,
    layout: Rc<Cell<Layout>>,
    blink_on: bool,
    last_input: Instant,
    bell_until: Option<Instant>,
    drag: LeftDrag,
    /// Cell of the last mouse report, so motion is sent once per cell.
    last_report: Option<(usize, usize)>,
    /// Last mouse position of a selection drag.
    drag_pos: Point<Pixels>,
    autoscrolling: bool,
    scroll_accum: f32,
    pub active_in_tab: bool,
    /// The window's zoom, px added to the configured font size.
    font_zoom: f32,
    palette_theme: String,
    find: Option<(Entity<FindBar>, Subscription)>,
    /// Link under the mouse while the open-link modifier is held.
    hover_link: Option<Link>,
    /// IME composition in progress (pre-edit text), drawn at the cursor.
    marked: Option<String>,
    /// Debounced search for the query being typed.
    find_task: Option<Task<()>>,
    /// Paste Image copying the clipboard image to the pane's host; cleared
    /// when it finishes.
    image_upload: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(request: LaunchRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_backend(request, None, window, cx)
    }

    /// Like [`Self::new`], but `external` replaces the PTY when given.
    pub fn with_backend(
        request: LaunchRequest,
        external: Option<ExternalBackend>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.global::<AppState>();
        let settings = state.settings.clone();
        let palette = cx.theme().theme.terminal;
        let session = request.session.unwrap_or_else(redshell_core::new_session_id);
        let mut size = GridSize::default();
        if let Some((cols, rows)) = external.as_ref().and_then(|e| e.size).filter(|(c, r)| *c > 0 && *r > 0) {
            (size.cols, size.rows) = (cols, rows);
        }

        let observer: Option<Box<dyn redshell_core::SessionObserver>> = match (&state.history, request.read_only) {
            (Some(history), false) => {
                Some(Box::new(history.begin_session(session, &request.profile, size.cols, size.rows)))
            }
            _ => None,
        };

        let opts = TerminalOptions {
            size,
            scrollback: settings.terminal.scrollback_lines,
            palette,
            term_env: settings.terminal.term.clone(),
            observer,
            prelude: request.prelude.clone(),
        };

        let (terminal, error) = if request.read_only {
            (Some(Rc::new(Terminal::detached(opts))), None)
        } else if let Some(external) = external {
            match Terminal::external(opts, external.io) {
                Ok((t, feed)) => {
                    (external.connect)(feed);
                    (Some(Rc::new(t)), None)
                }
                Err(err) => (None, Some(format!("{err:#}"))),
            }
        } else {
            let mut spec = request.profile.command.clone();
            for (k, v) in &settings.terminal.env {
                spec.env.entry(k.clone()).or_insert_with(|| v.clone());
            }
            spec.env.insert("REDSHELL_SESSION".into(), session.to_string());
            if settings.terminal.shell_integration
                && is_shell(&request.profile)
                && let Err(err) = ShellIntegration::new(&state.paths.data_dir).apply(&mut spec)
            {
                log::warn!("shell integration not loaded: {err}");
            }
            match Terminal::spawn(&spec, opts) {
                Ok(t) => (Some(Rc::new(t)), None),
                Err(err) => (None, Some(format!("{err:#}"))),
            }
        };

        let focus = cx.focus_handle();
        let mut tasks = Vec::new();
        if let Some(t) = &terminal {
            tasks.push(Self::pump_events(t, cx));
        }
        tasks.push(Self::blink_loop(window, cx));

        cx.on_focus(&focus, window, |this: &mut Self, _w, cx| {
            this.has_activity = false;
            cx.emit(TerminalViewEvent::Focused);
            cx.notify();
        })
        .detach();

        Self {
            session,
            profile: request.profile,
            terminal,
            error,
            read_only: request.read_only,
            title: None,
            custom_title: None,
            cwd: None,
            exited: if request.read_only { Some(None) } else { None },
            has_activity: false,
            focus,
            layout: Rc::new(Cell::new(Layout::default())),
            blink_on: true,
            last_input: Instant::now(),
            bell_until: None,
            drag: LeftDrag::Idle,
            last_report: None,
            drag_pos: Point::default(),
            autoscrolling: false,
            scroll_accum: 0.0,
            active_in_tab: true,
            font_zoom: 0.0,
            palette_theme: cx.theme().theme.id.clone(),
            find: None,
            hover_link: None,
            marked: None,
            find_task: None,
            image_upload: None,
            _tasks: tasks,
        }
    }

    /// Bridges the engine's blocking channel into the GPUI executor.
    fn pump_events(terminal: &Rc<Terminal>, cx: &mut Context<Self>) -> Task<()> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let source = terminal.events().clone();
        std::thread::Builder::new()
            .name("redshell-term-events".into())
            .spawn(move || {
                for ev in source.iter() {
                    let last = matches!(ev, TerminalEvent::Exited(_));
                    if tx.unbounded_send(ev).is_err() || last {
                        break;
                    }
                }
            })
            .ok();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |this, cx| this.handle_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn blink_loop(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let alive = this.update(cx, |this, cx| {
                    let blink = cx.global::<AppState>().settings.appearance.cursor_blink;
                    let idle = this.last_input.elapsed() > Duration::from_millis(600);
                    let next = if blink && idle { !this.blink_on } else { true };
                    if next != this.blink_on {
                        this.blink_on = next;
                        cx.notify();
                    }
                    if this.bell_until.is_some_and(|t| t < Instant::now()) {
                        this.bell_until = None;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn handle_event(&mut self, ev: TerminalEvent, cx: &mut Context<Self>) {
        match ev {
            TerminalEvent::Wakeup => {
                if let Some(t) = &self.terminal {
                    t.ack_wakeup();
                }
                if !self.active_in_tab && !self.has_activity {
                    self.has_activity = true;
                    cx.emit(TerminalViewEvent::Activity);
                }
                cx.notify();
            }
            TerminalEvent::Title(title) => {
                self.title = Some(title);
                cx.emit(TerminalViewEvent::TitleChanged);
                cx.notify();
            }
            TerminalEvent::ResetTitle => {
                self.title = None;
                cx.emit(TerminalViewEvent::TitleChanged);
            }
            TerminalEvent::Bell => {
                if cx.global::<AppState>().settings.terminal.visual_bell {
                    self.bell_until = Some(Instant::now() + Duration::from_millis(150));
                }
                cx.emit(TerminalViewEvent::Bell);
                cx.notify();
            }
            TerminalEvent::ClipboardStore(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            TerminalEvent::Cwd(cwd) => {
                self.cwd = Some(cwd);
                cx.emit(TerminalViewEvent::TitleChanged);
            }
            TerminalEvent::CommandFinished(_) => {}
            TerminalEvent::Exited(code) => {
                self.exited = Some(code);
                cx.emit(TerminalViewEvent::Exited(code));
                cx.notify();
            }
        }
    }

    // ----- public API used by the workspace --------------------------------

    pub fn title(&self) -> String {
        if let Some(t) = &self.custom_title {
            return t.clone();
        }
        if let Some(t) = self.title.as_ref().filter(|t| !t.trim().is_empty()) {
            return t.clone();
        }
        if let Some(cwd) = &self.cwd {
            return short_path(cwd);
        }
        self.profile.name.clone()
    }

    pub fn kind(&self) -> LaunchKind {
        self.profile.kind
    }

    pub fn terminal(&self) -> Option<&Rc<Terminal>> {
        self.terminal.as_ref()
    }

    pub fn is_alive(&self) -> bool {
        self.exited.is_none() && self.terminal.is_some()
    }

    /// `true` when closing would interrupt a program: anything but an idle
    /// shell. An agent, SSH or editor tab is its program, so it counts while
    /// it lives; closing a multiplexer tab only detaches, so it never does.
    pub fn has_running_job(&self) -> bool {
        self.is_alive()
            && match self.profile.kind {
                LaunchKind::Multiplexer => false,
                _ if is_shell(&self.profile) => self.terminal.as_ref().is_some_and(|t| t.has_foreground_job()),
                _ => true,
            }
    }

    /// Best known working directory.
    pub fn current_dir(&self) -> Option<std::path::PathBuf> {
        if let Some(cwd) = &self.cwd {
            let p = std::path::PathBuf::from(cwd);
            if p.is_dir() {
                return Some(p);
            }
        }
        self.terminal.as_ref().and_then(|t| t.process_cwd())
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    /// Applies the window's zoom (px added to the configured font size).
    pub fn set_font_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if self.font_zoom != zoom {
            self.font_zoom = zoom;
            cx.notify();
        }
    }

    pub fn send_text(&mut self, text: &str) {
        if let Some(t) = self.terminal.as_ref().filter(|_| self.is_alive()) {
            t.write(text.as_bytes());
            self.last_input = Instant::now();
            self.blink_on = true;
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(t) = self.terminal.as_ref().filter(|_| self.is_alive()) {
            t.paste(text);
        }
    }

    pub fn bracketed_paste(&self) -> bool {
        self.terminal.as_ref().is_some_and(|t| t.input_modes().bracketed_paste)
    }

    pub fn copy_selection(&self, cx: &mut App) -> bool {
        match self.terminal.as_ref().and_then(|t| t.selection_text()) {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    pub fn grid_size(&self) -> Option<GridSize> {
        self.terminal.as_ref().map(|t| t.size())
    }

    pub fn kill(&self) {
        if let Some(t) = &self.terminal {
            t.kill();
        }
    }

    // ----- pane commands ------------------------------------------------------

    /// Commands from the table that act on the pane itself; the workspace
    /// routes them to the active view's [`Self::run_command`].
    pub fn handles_command(id: &str) -> bool {
        matches!(
            id,
            "terminal.copy"
                | "terminal.copy_or_interrupt"
                | "terminal.prev_prompt"
                | "terminal.next_prompt"
                | "terminal.find"
                | "terminal.find_next"
                | "terminal.find_prev"
                | "terminal.paste_image"
        )
    }

    /// Runs a pane command. Returns false when it declines, so the key that
    /// triggered it goes on to the program: Find Next/Previous (F3) only act
    /// while the find bar is open, leaving F3 to mc or htop otherwise, and
    /// Paste Image only uploads to remote panes, one image at a time (see
    /// [`image_paste`]).
    pub fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.terminal.clone() else { return false };
        match id {
            "terminal.find_next" | "terminal.find_prev" if self.find.is_none() => return false,
            "terminal.copy" => {
                self.copy_selection(cx);
            }
            // Windows Terminal's Ctrl+C: copying ends the selection, so the
            // next press interrupts again.
            "terminal.copy_or_interrupt" => {
                if self.copy_selection(cx) {
                    t.clear_selection();
                } else {
                    self.send_text("\x03");
                }
            }
            "terminal.find" => self.open_find(window, cx),
            "terminal.find_next" => self.find_step(SearchDirection::Older, cx),
            "terminal.find_prev" => self.find_step(SearchDirection::Newer, cx),
            // One upload at a time: while it runs the key goes to the program.
            "terminal.paste_image" if self.image_upload.is_some() => return false,
            "terminal.paste_image" if self.is_alive() => match image_paste::start(&self.profile, cx) {
                Some(upload) => self.image_upload = Some(upload),
                None => return false,
            },
            "terminal.prev_prompt" => {
                t.jump_to_prompt(true);
            }
            "terminal.next_prompt" => {
                t.jump_to_prompt(false);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    // ----- find ----------------------------------------------------------------

    /// Shows (or refocuses) the find bar, seeded with a one-line selection.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seed =
            self.terminal.as_ref().and_then(|t| t.selection_text()).filter(|s| !s.contains('\n') && s.len() <= 200);
        let bar = match &self.find {
            Some((bar, _)) => bar.clone(),
            None => {
                let bar = cx.new(|cx| FindBar::new(window, cx));
                let sub = cx.subscribe_in(&bar, window, |this, _, ev: &FindEvent, window, cx| match ev {
                    FindEvent::Query(q) => this.schedule_search(q.clone(), cx),
                    FindEvent::Step(dir) => this.find_step(*dir, cx),
                    FindEvent::Close => this.close_find(window, cx),
                });
                self.find = Some((bar.clone(), sub));
                bar
            }
        };
        if let Some(seed) = seed {
            bar.update(cx, |b, cx| b.set_text(&seed, cx));
        }
        bar.read(cx).focus(window, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.find_task = None;
        if let Some(t) = &self.terminal {
            t.end_search();
        }
        self.focus.focus(window);
        cx.notify();
    }

    /// Runs the search shortly after typing pauses (counting matches walks
    /// the whole scrollback).
    fn schedule_search(&mut self, query: SearchQuery, cx: &mut Context<Self>) {
        self.find_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let _ = this.update(cx, |this, cx| this.run_search(&query, cx));
        }));
    }

    fn run_search(&mut self, query: &SearchQuery, cx: &mut Context<Self>) {
        self.find_task = None;
        let (Some(t), Some((bar, _))) = (&self.terminal, &self.find) else { return };
        let status = match t.search(query) {
            Ok(s) => FindStatus::Found(s),
            Err(_) => FindStatus::Invalid,
        };
        bar.update(cx, |b, cx| b.set_status(status, cx));
        cx.notify();
    }

    fn find_step(&mut self, dir: SearchDirection, cx: &mut Context<Self>) {
        let Some((bar, _)) = &self.find else { return };
        if self.find_task.is_some() {
            // The typed query has not been applied yet.
            let query = bar.read(cx).query(cx);
            return self.run_search(&query, cx);
        }
        let Some(t) = &self.terminal else { return };
        let status = t.search_step(dir);
        bar.update(cx, |b, cx| b.set_status(FindStatus::Found(status), cx));
        cx.notify();
    }

    // ----- input -------------------------------------------------------------

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return; // a child (the find bar) has focus
        }
        let k = &ev.keystroke;
        let m = k.modifiers;
        if m.platform {
            return; // ⌘ shortcuts belong to the app (bindings run first)
        }
        let Some(terminal) = self.terminal.clone() else { return };
        if !self.is_alive() {
            return;
        }
        // Text-producing keys are left to the platform, which delivers them
        // (and IME/dead-key compositions) exactly once through
        // `EntityInputHandler::replace_text_in_range`. While a composition is
        // in progress, every unmodified key belongs to the input method.
        let plain = !m.control && !m.alt && !m.function;
        if plain && (self.marked.is_some() || k.key_char.as_deref().is_some_and(is_text)) {
            return;
        }
        let mods = KeyMods { ctrl: m.control, alt: m.alt, shift: m.shift };
        let key = k.key.as_str();
        let Some(bytes) = encode_key(key, k.key_char.as_deref(), mods, terminal.input_modes()) else { return };
        if key == "enter"
            && !m.control
            && !m.alt
            && let Some(cmd) = terminal.capture_submitted_command()
        {
            cx.emit(TerminalViewEvent::CommandSubmitted(cmd));
        }
        terminal.write(&bytes);
        self.last_input = Instant::now();
        self.blink_on = true;
        cx.stop_propagation();
        cx.notify();
    }

    /// Whether mouse events go to the program: it tracks the mouse and the
    /// bypass modifier is not held. Shift bypasses everywhere (xterm, Windows
    /// Terminal); Option does too on macOS, as in iTerm2.
    fn reports_mouse(&self, mods: &Modifiers) -> bool {
        let bypass = mods.shift || (cfg!(target_os = "macos") && mods.alt);
        !bypass && self.terminal.as_ref().is_some_and(|t| t.mouse_protocol().is_some())
    }

    /// Reports a mouse event at `pos`; motion only when it reaches a new cell.
    fn report_mouse(
        &mut self,
        button: redshell_terminal::MouseButton,
        action: MouseAction,
        pos: Point<Pixels>,
        mods: &Modifiers,
    ) {
        let Some(t) = &self.terminal else { return };
        let (row, col, _) = self.layout.get().cell_at(pos);
        if action == MouseAction::Motion && self.last_report == Some((row, col)) {
            return;
        }
        self.last_report = Some((row, col));
        let mods = KeyMods { ctrl: mods.control, alt: mods.alt, shift: false };
        t.report_mouse(MouseReport { button, action, col, row, mods });
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        // Tell the workspace right away rather than when the focus change is
        // observed on the next frame, so a shortcut pressed straight after
        // the click already targets this pane.
        cx.emit(TerminalViewEvent::Focused);
        let Some(t) = self.terminal.clone() else { return };
        let layout = self.layout.get();
        let (line, col, right) = layout.cell_at(ev.position);
        if ev.button == MouseButton::Left
            && link_modifier(&ev.modifiers)
            && let Some(link) = t.link_at(line, col)
        {
            cx.open_url(&link.uri);
            return;
        }
        if ev.button == MouseButton::Left && self.reports_mouse(&ev.modifiers) {
            // A click elsewhere ends the selection, as in other terminals.
            t.clear_selection();
            self.drag = LeftDrag::Reporting;
            self.report_mouse(redshell_terminal::MouseButton::Left, MouseAction::Press, ev.position, &ev.modifiers);
            return;
        }
        match ev.button {
            MouseButton::Left => {
                t.start_selection(line, col, right, ev.click_count.min(3) as u8);
                self.drag = LeftDrag::Selecting;
                self.drag_pos = ev.position;
            }
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    cx.emit(TerminalViewEvent::Paste(text));
                }
            }
            MouseButton::Right => {
                if !self.copy_selection(cx)
                    && let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                {
                    cx.emit(TerminalViewEvent::Paste(text));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Underlines the link under the mouse while Ctrl (⌘ on macOS) is held.
    fn update_hover(&mut self, pos: Point<Pixels>, modifiers: &Modifiers, cx: &mut Context<Self>) {
        let layout = self.layout.get();
        let inside = pos.x >= layout.origin.x
            && pos.y >= layout.origin.y
            && pos.x < layout.origin.x + layout.cell_width * layout.cols as f32
            && pos.y < layout.origin.y + layout.line_height * layout.rows as f32;
        let link = match &self.terminal {
            Some(t) if inside && link_modifier(modifiers) => {
                let (line, col, _) = layout.cell_at(pos);
                t.link_at(line, col)
            }
            _ => None,
        };
        if link != self.hover_link {
            self.hover_link = link;
            cx.notify();
        }
    }

    fn on_modifiers_changed(&mut self, ev: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.update_hover(window.mouse_position(), &ev.modifiers, cx);
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.update_hover(ev.position, &ev.modifiers, cx);
        if ev.pressed_button.is_none() && self.reports_mouse(&ev.modifiers) {
            self.report_mouse(redshell_terminal::MouseButton::None, MouseAction::Motion, ev.position, &ev.modifiers);
        }
    }

    /// Window-wide mouse move with the left button held: reports the drag
    /// to a program that tracks the mouse, or extends a selection even when
    /// the drag leaves the pane, scrolling while the mouse is above or below it.
    fn on_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        match self.drag {
            LeftDrag::Idle => return,
            LeftDrag::Reporting => {
                self.report_mouse(
                    redshell_terminal::MouseButton::Left,
                    MouseAction::Motion,
                    ev.position,
                    &ev.modifiers,
                );
                return;
            }
            LeftDrag::Selecting => {}
        }
        self.drag_pos = ev.position;
        self.extend_selection(cx);
        if !self.autoscrolling && self.autoscroll_speed() != 0 {
            self.autoscrolling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let go_on = this.update(cx, |this, cx| {
                        let speed = this.autoscroll_speed();
                        if this.drag != LeftDrag::Selecting || speed == 0 {
                            this.autoscrolling = false;
                            return false;
                        }
                        if let Some(t) = &this.terminal {
                            t.scroll_lines(speed);
                        }
                        this.extend_selection(cx);
                        true
                    });
                    if !go_on.unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Lines per tick to scroll while dragging outside the grid: positive
    /// scrolls into the history, faster the further away the mouse is.
    fn autoscroll_speed(&self) -> i32 {
        let layout = self.layout.get();
        if layout.line_height <= px(0.) {
            return 0;
        }
        let top = layout.origin.y;
        let bottom = top + layout.line_height * layout.rows as f32;
        let y = self.drag_pos.y;
        let speed = if y < top {
            1 + ((top - y) / layout.line_height) as i32
        } else if y >= bottom {
            -1 - ((y - bottom) / layout.line_height) as i32
        } else {
            0
        };
        speed.clamp(-10, 10)
    }

    fn extend_selection(&self, cx: &mut Context<Self>) {
        if let Some(t) = &self.terminal {
            let (line, col, right) = self.layout.get().cell_at(self.drag_pos);
            t.update_selection(line, col, right);
            cx.notify();
        }
    }

    /// Window-wide mouse up: finishes a selection or a reported drag
    /// wherever the button was released.
    fn end_drag(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        if ev.button != MouseButton::Left {
            return;
        }
        match std::mem::take(&mut self.drag) {
            LeftDrag::Idle => {}
            LeftDrag::Selecting => {
                if cx.global::<AppState>().settings.terminal.copy_on_select {
                    self.copy_selection(cx);
                }
            }
            LeftDrag::Reporting => {
                self.report_mouse(
                    redshell_terminal::MouseButton::Left,
                    MouseAction::Release,
                    ev.position,
                    &ev.modifiers,
                );
            }
        }
    }

    /// Wheel: Ctrl zooms; otherwise the wheel goes to a program that tracks
    /// the mouse, becomes arrow keys on the alternate screen, or scrolls the
    /// scrollback. Shift always scrolls RedShell's own scrollback.
    fn on_scroll(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.terminal.clone() else { return };
        let layout = self.layout.get();
        let shift = ev.modifiers.shift;
        self.scroll_accum += wheel_lines(ev.delta, shift, layout.line_height, layout.rows);
        let whole = self.scroll_accum.trunc() as i32;
        if whole == 0 {
            return;
        }
        self.scroll_accum -= whole as f32;
        if ev.modifiers.control {
            // One font size step per event, however many lines it is worth.
            let zoom: Box<dyn gpui::Action> = if whole > 0 { Box::new(ZoomIn) } else { Box::new(ZoomOut) };
            window.dispatch_action(zoom, cx);
            return;
        }
        let mode = t.mode();
        if self.reports_mouse(&ev.modifiers) {
            let button = if whole > 0 {
                redshell_terminal::MouseButton::WheelUp
            } else {
                redshell_terminal::MouseButton::WheelDown
            };
            for _ in 0..whole.unsigned_abs().min(10) {
                self.report_mouse(button, MouseAction::Press, ev.position, &ev.modifiers);
            }
        } else if !shift && mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let seq: &[u8] = match (whole > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..whole.unsigned_abs().min(20) {
                t.write(seq);
            }
        } else {
            t.scroll_lines(whole);
        }
        cx.notify();
    }

    fn paint_style(&self, window: &Window, cx: &App) -> PaintStyle {
        let a = &cx.global::<AppState>().settings.appearance;
        let mut f = font(SharedString::from(a.font_family.clone()));
        f.fallbacks = Some(FontFallbacks::from_fonts(a.font_fallbacks.clone()));
        f.weight = FontWeight(a.font_weight as f32);
        let focused = self.focus.is_focused(window);
        PaintStyle {
            font: f,
            font_size: px(AppearanceSettings::clamp_font_size(a.font_size + self.font_zoom)),
            line_height_mul: a.line_height,
            letter_spacing: px(a.letter_spacing),
            padding: px(a.padding),
            surfaces: Surfaces::new(a),
            theme_bg: cx.theme().theme.terminal.background,
            dim: if self.active_in_tab || focused { 0.0 } else { a.inactive_pane_dim },
            snapshot: SnapshotOptions {
                bold_is_bright: a.bold_is_bright,
                cursor_visible: self.blink_on,
                focused,
                default_cursor: match a.cursor_style {
                    CursorStyle::Block => CursorShape::Block,
                    CursorStyle::Bar => CursorShape::Bar,
                    CursorStyle::Underline => CursorShape::Underline,
                    CursorStyle::Hollow => CursorShape::Hollow,
                },
            },
            selection_hint: alpha(cx.theme().ui().primary, 0.8),
            match_bg: alpha(cx.theme().ui().primary, 0.3),
            match_outline: cx.theme().ui().primary.into(),
            link: cx.theme().ui().primary.into(),
        }
    }
}

/// Lines per wheel notch on top of what the platform reports. Windows (the
/// system's lines per notch), X11 and Wayland already deliver 3 lines a
/// notch; macOS reports about one, so it gets xterm's 3.
const WHEEL_NOTCH_LINES: f32 = if cfg!(target_os = "macos") { 3.0 } else { 1.0 };

/// Lines one wheel event scrolls (positive: into the history), at most a
/// page, which also caps Windows' "one screen at a time" setting. GPUI turns
/// Shift+wheel into a horizontal delta, so with Shift that delta counts.
fn wheel_lines(delta: ScrollDelta, shift: bool, line_height: Pixels, rows: usize) -> f32 {
    let lines = match delta {
        ScrollDelta::Lines(p) => (if shift && p.y == 0.0 { p.x } else { p.y }) * WHEEL_NOTCH_LINES,
        ScrollDelta::Pixels(p) => (if shift && p.y == px(0.) { p.x } else { p.y }) / line_height.max(px(1.0)),
    };
    let page = rows.max(1) as f32;
    lines.clamp(-page, page)
}

/// Printable text (no control characters), as produced by a plain key.
fn is_text(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(char::is_control)
}

/// Ctrl+click opens links (⌘+click on macOS), like most terminals.
fn link_modifier(m: &Modifiers) -> bool {
    if cfg!(target_os = "macos") { m.platform } else { m.control && !m.alt }
}

/// `path` with the home directory shown as `~`.
fn short_path(path: &str) -> String {
    match dirs::home_dir() {
        Some(home) => shorten_home(path, &home, cfg!(windows)),
        None => path.to_owned(),
    }
}

/// Replaces a leading `home` with `~`, matching whole path components
/// (`/home/al` is not a prefix of `/home/alice`), case-insensitively where
/// the file system usually is.
fn shorten_home(path: &str, home: &std::path::Path, ignore_case: bool) -> String {
    let same = |a: std::path::Component, b: std::path::Component| {
        let (a, b) = (a.as_os_str().to_string_lossy(), b.as_os_str().to_string_lossy());
        if ignore_case { a.to_lowercase() == b.to_lowercase() } else { a == b }
    };
    let mut rest = std::path::Path::new(path).components();
    let home_parts: Vec<_> = home.components().collect();
    if home_parts.is_empty() || !home_parts.iter().all(|h| rest.next().is_some_and(|p| same(p, *h))) {
        return path.to_owned();
    }
    let rest = rest.as_path();
    if rest.as_os_str().is_empty() {
        "~".to_owned()
    } else {
        format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
    }
}

/// Where a run of text sits on the grid.
#[derive(Clone, Copy)]
struct GridCell {
    x: Pixels,
    y: Pixels,
    cells: usize,
    cw: Pixels,
    lh: Pixels,
}

/// Paints `text` so that it stays on the cell grid. A run whose shaped width
/// does not match its cells (a bold or italic face with different advances,
/// or a fallback font) is painted glyph by glyph at each cell; a lone wide
/// glyph narrower than its two cells is centred in them.
fn paint_cells(
    text: &str,
    at: GridCell,
    font_size: Pixels,
    run: &dyn Fn(usize) -> TextRun,
    window: &mut Window,
    cx: &mut App,
) {
    let text_system = window.text_system().clone();
    let span = at.cw * at.cells as f32;
    let shaped = text_system.shape_line(text.to_owned().into(), font_size, &[run(text.len())], None);
    let chars = text.chars().count();
    if chars > 1 && chars == at.cells && (shaped.width - span).abs() > px(0.5) {
        for (i, (offset, ch)) in text.char_indices().enumerate() {
            let glyph = &text[offset..offset + ch.len_utf8()];
            let shaped = text_system.shape_line(glyph.to_owned().into(), font_size, &[run(glyph.len())], None);
            let _ = shaped.paint(point(at.x + at.cw * i as f32, at.y), at.lh, window, cx);
        }
        return;
    }
    let dx = if at.cells == 2 && shaped.width < span { (span - shaped.width) / 2. } else { px(0.) };
    let _ = shaped.paint(point(at.x + dx, at.y), at.lh, window, cx);
}

/// View state painted on top of the grid.
struct FrameExtras {
    /// Hovered link to underline.
    link: Option<Link>,
    /// IME pre-edit text.
    marked: Option<String>,
}

/// Paints one frame of the grid.
fn paint_grid(
    bounds: Bounds<Pixels>,
    snap: &Snapshot,
    style: &PaintStyle,
    layout: Layout,
    extras: &FrameExtras,
    window: &mut Window,
    cx: &mut App,
) {
    // The base colour and the background image sit under the panes (see
    // `Surfaces`), so default-background cells stay unpainted. Only a
    // background an app set itself (OSC 11) is filled, over the image.
    if snap.default_bg != style.theme_bg {
        window.paint_quad(fill(bounds, style.surfaces.terminal(snap.default_bg)));
    }

    let cw = layout.cell_width;
    let lh = layout.line_height;
    let origin = layout.origin;
    let cell_rect = |line: usize, col: usize, cols: usize| {
        Bounds::new(point(origin.x + cw * col as f32, origin.y + lh * line as f32), size(cw * cols as f32, lh))
    };

    for span in &snap.backgrounds {
        window.paint_quad(fill(
            cell_rect(span.line, span.col_start, span.col_end - span.col_start),
            Hsla::from(span.color),
        ));
    }

    for m in &snap.matches {
        let r = cell_rect(m.line, m.col_start, m.col_end - m.col_start);
        if m.current {
            window.paint_quad(gpui::outline(r, style.match_outline, gpui::BorderStyle::Solid));
        } else {
            window.paint_quad(fill(r, style.match_bg));
        }
    }

    // Block cursor sits behind the glyph.
    let cursor = snap.cursor;
    if let Some(c) = cursor.filter(|c| c.shape == CursorShape::Block) {
        window.paint_quad(fill(cell_rect(c.line, c.col, if c.wide { 2 } else { 1 }), Hsla::from(c.color)));
    }

    for (line_idx, segments) in snap.lines.iter().enumerate() {
        let y = origin.y + lh * line_idx as f32;
        for seg in segments {
            let mut f = style.font.clone();
            if seg.bold {
                f.weight = FontWeight::BOLD;
            }
            if seg.italic {
                f.style = FontStyle::Italic;
            }
            let fg: Hsla = seg.fg.into();
            let run = |len: usize, color: Hsla| TextRun {
                len,
                font: f.clone(),
                color,
                background_color: None,
                underline: seg.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: seg
                    .strikethrough
                    .then_some(StrikethroughStyle { thickness: px(1.), color: Some(color) }),
            };
            let mut text = |part: &str, col: usize, cells: usize, color: Hsla| {
                let cell = GridCell { x: origin.x + cw * col as f32, y, cells, cw, lh };
                paint_cells(part, cell, style.font_size, &|len| run(len, color), window, cx);
            };
            // Glyph under a block cursor is drawn in the cursor-text colour.
            let under_cursor = cursor.filter(|c| {
                c.shape == CursorShape::Block && c.line == line_idx && c.col >= seg.col && c.col < seg.col + seg.cells
            });
            match under_cursor {
                Some(c) if seg.text.is_ascii() => {
                    let split = c.col - seg.col;
                    let (a, rest) = seg.text.split_at(split);
                    let (b, d) = rest.split_at(1.min(rest.len()));
                    let mut col = seg.col;
                    for (part, color) in [(a, fg), (b, Hsla::from(c.text_color)), (d, fg)] {
                        if !part.is_empty() {
                            text(part, col, part.len(), color);
                        }
                        col += part.len();
                    }
                }
                Some(c) => text(&seg.text, seg.col, seg.cells, c.text_color.into()),
                None => text(&seg.text, seg.col, seg.cells, fg),
            }
        }
    }

    if let Some(c) = cursor {
        let r = cell_rect(c.line, c.col, if c.wide { 2 } else { 1 });
        let color: Hsla = c.color.into();
        match c.shape {
            CursorShape::Bar => window.paint_quad(fill(Bounds::new(r.origin, size(px(2.), lh)), color)),
            CursorShape::Underline => window.paint_quad(fill(
                Bounds::new(point(r.origin.x, r.origin.y + lh - px(2.)), size(r.size.width, px(2.))),
                color,
            )),
            CursorShape::Hollow => window.paint_quad(gpui::outline(r, color, gpui::BorderStyle::Solid)),
            _ => {}
        }
    }

    // IME pre-edit text, underlined, over the cursor cell.
    if let (Some(text), Some((line, col))) = (extras.marked.as_deref(), layout.cursor) {
        let color: Hsla = snap.default_fg.into();
        let run = TextRun {
            len: text.len(),
            font: style.font.clone(),
            color,
            background_color: None,
            underline: Some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(text.to_owned().into(), style.font_size, &[run], None);
        let at = point(origin.x + cw * col as f32, origin.y + lh * line as f32);
        window.paint_quad(fill(Bounds::new(at, size(shaped.width.max(cw), lh)), Hsla::from(snap.default_bg)));
        let _ = shaped.paint(at, lh, window, cx);
    }

    if let Some(link) = &extras.link {
        for &(line, from, to) in &link.spans {
            let r = cell_rect(line, from, to - from);
            window.paint_quad(fill(
                Bounds::new(point(r.origin.x, r.origin.y + lh - px(2.)), size(r.size.width, px(1.))),
                style.link,
            ));
        }
    }

    // Scroll position indicator.
    if snap.display_offset > 0 && snap.history_size > 0 {
        let total = (snap.history_size + snap.rows) as f32;
        let h = (bounds.size.height * (snap.rows as f32 / total)).max(px(24.));
        let progress = 1.0 - snap.display_offset as f32 / snap.history_size as f32;
        let y = bounds.origin.y + (bounds.size.height - h) * progress.clamp(0.0, 1.0);
        window.paint_quad(
            fill(Bounds::new(point(bounds.right() - px(5.), y), size(px(3.), h)), style.selection_hint)
                .corner_radii(px(2.)),
        );
    }

    if style.dim > 0.0 {
        window.paint_quad(fill(bounds, Hsla::from(snap.default_bg.with_alpha(style.dim))));
    }
}

/// Text input from the platform: typed characters, IME commits and
/// pre-edit (marked) text. The terminal has no editable document, so ranges
/// only ever refer to the marked text.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_deref()?;
        let units: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted_range = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_deref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_deref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.send_text(text);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.get();
        let (line, col) = layout.cursor?;
        let x = layout.origin.x + layout.cell_width * (col + range_utf16.start) as f32;
        let y = layout.origin.y + layout.line_height * line as f32;
        Some(Bounds::new(point(x, y), size(layout.cell_width, layout.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        if t.theme.id != self.palette_theme {
            self.palette_theme = t.theme.id.clone();
            if let Some(term) = &self.terminal {
                term.set_palette(t.theme.terminal);
            }
        }
        let style = self.paint_style(window, cx);
        let layout_cell = self.layout.clone();
        let terminal = self.terminal.clone();
        let bell = self.bell_until.is_some();
        let extras = FrameExtras { link: self.hover_link.clone(), marked: self.marked.clone() };
        let entity = cx.entity();
        let focus = self.focus.clone();

        let grid = canvas(
            {
                let style = style.clone();
                move |bounds, window, _cx| {
                    let text_system = window.text_system().clone();
                    let font_id = text_system.resolve_font(&style.font);
                    let advance = text_system
                        .advance(font_id, style.font_size, 'm')
                        .map(|s| s.width)
                        .unwrap_or(style.font_size * 0.6);
                    // Runs narrower than their cells are painted glyph by
                    // glyph at each cell, which spaces the letters out.
                    let cell_width = (advance + style.letter_spacing).max(px(1.));
                    let line_height = (style.font_size * style.line_height_mul).round();
                    let inner_w = (bounds.size.width - style.padding * 2.).max(cell_width);
                    let inner_h = (bounds.size.height - style.padding * 2.).max(line_height);
                    let cols = ((inner_w / cell_width).floor() as usize).clamp(2, 1000);
                    let rows = ((inner_h / line_height).floor() as usize).clamp(1, 500);
                    let layout = Layout {
                        origin: point(bounds.origin.x + style.padding, bounds.origin.y + style.padding),
                        cell_width,
                        line_height,
                        cols,
                        rows,
                        cursor: None,
                    };
                    let snapshot = terminal.as_ref().map(|t| {
                        t.resize(GridSize {
                            cols: cols as u16,
                            rows: rows as u16,
                            cell_width: f32::from(cell_width) as u16,
                            cell_height: f32::from(line_height) as u16,
                        });
                        t.snapshot(style.snapshot)
                    });
                    (layout, snapshot)
                }
            },
            move |bounds, (layout, snapshot), window, cx| {
                let view = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        view.update(cx, |v, cx| v.on_drag(ev, cx));
                    }
                });
                let view = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        view.update(cx, |v, cx| v.end_drag(ev, cx));
                    }
                });
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                layout_cell.set(layout);
                if let Some(snap) = snapshot {
                    let layout = Layout { cursor: snap.cursor_pos, ..layout };
                    layout_cell.set(layout);
                    paint_grid(bounds, &snap, &style, layout, &extras, window, cx);
                }
            },
        )
        .size_full();

        let overlay = if let Some(err) = &self.error {
            Some(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(24.))
                    .child(
                        div().text_color(ui.destructive).text_size(t.ui_size + px(2.)).child("Could not start session"),
                    )
                    .child(
                        div()
                            .text_color(ui.muted_foreground)
                            .text_size(t.text_sm())
                            .child(SharedString::from(err.clone())),
                    )
                    .child(
                        div()
                            .text_color(ui.muted_foreground)
                            .text_size(t.text_xs())
                            .child(SharedString::from(self.profile.command.display())),
                    )
                    .into_any_element(),
            )
        } else if let Some(code) = self.exited.filter(|_| !self.read_only) {
            let this = cx.entity().downgrade();
            let label = match code {
                Some(0) | None => "Session ended".to_owned(),
                Some(c) => format!("Session ended with error code {c}"),
            };
            Some(
                div()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(0.))
                    .right(px(0.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .pl(px(14.))
                            .pr(px(6.))
                            .py(px(6.))
                            .rounded(t.radius_xl())
                            .border_1()
                            .border_color(ui.border)
                            .bg(ui.popover)
                            .shadow_lg()
                            .text_size(t.text_sm())
                            .text_color(ui.popover_foreground)
                            .child(div().size(px(8.)).rounded_full().bg(if code.unwrap_or(0) == 0 {
                                ui.muted_foreground
                            } else {
                                ui.destructive
                            }))
                            .child(div().font_weight(gpui::FontWeight::MEDIUM).child(SharedString::from(label)))
                            .child(div().text_color(ui.muted_foreground).child("Output saved in history"))
                            .child(div().w(px(4.)))
                            .child(
                                Button::new("exited-restart")
                                    .label("Restart")
                                    .icon(IconName::Refresh)
                                    .size(ButtonSize::Sm)
                                    .variant(ButtonVariant::Secondary)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(crate::commands::RestartSession), cx)
                                    }),
                            )
                            .child(
                                Button::new("exited-close")
                                    .label("Close")
                                    .size(ButtonSize::Sm)
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(move |_, _, cx| {
                                        this.update(cx, |_, cx| cx.emit(TerminalViewEvent::CloseRequested)).ok();
                                    }),
                            ),
                    )
                    .into_any_element(),
            )
        } else if self.read_only {
            Some(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(alpha(ui.primary, 0.15))
                    .text_color(ui.primary)
                    .text_size(t.text_xs())
                    .child(Icon::new(IconName::History).size(IconSize::XSmall).color(ui.primary))
                    .child("Recorded session · read-only")
                    .into_any_element(),
            )
        } else {
            None
        };

        div()
            .id(SharedString::from(format!("term-{}", self.session)))
            .track_focus(&self.focus)
            .key_context("Terminal")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(if self.hover_link.is_some() { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::IBeam })
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(grid)
            .children(overlay)
            .children(self.find.as_ref().map(|(bar, _)| div().absolute().top(px(8.)).right(px(12.)).child(bar.clone())))
            .when(bell, |d| d.child(div().absolute().inset_0().border_2().border_color(ui.primary.with_alpha(0.6))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{MAIN_SEPARATOR, Path};

    #[test]
    fn home_is_shortened_by_whole_components() {
        let home = Path::new("/home/al");
        assert_eq!(shorten_home("/home/al", home, false), "~");
        assert_eq!(shorten_home("/home/al/src", home, false), format!("~{MAIN_SEPARATOR}src"));
        assert_eq!(shorten_home("/home/alice/x", home, false), "/home/alice/x");
        assert_eq!(shorten_home("/HOME/AL/x", home, false), "/HOME/AL/x");
        assert_eq!(shorten_home("/HOME/AL/x", home, true), format!("~{MAIN_SEPARATOR}x"));
        assert_eq!(shorten_home("/etc", home, false), "/etc");
    }

    #[test]
    fn wheel_notches_take_the_platform_lines() {
        let lh = px(20.);
        let notch = |y| ScrollDelta::Lines(gpui::point(0.0, y));
        assert_eq!(wheel_lines(notch(3.0), false, lh, 40), 3.0 * WHEEL_NOTCH_LINES);
        assert_eq!(wheel_lines(notch(-1.0), false, lh, 40), -WHEEL_NOTCH_LINES);
        // Windows "one screen at a time" arrives as a huge line count.
        assert_eq!(wheel_lines(notch(4.0e9), false, lh, 40), 40.0);
        assert_eq!(wheel_lines(ScrollDelta::Pixels(gpui::point(px(0.), px(-50.))), false, lh, 40), -2.5);
    }

    #[test]
    fn shift_wheel_uses_the_horizontal_delta() {
        let lh = px(20.);
        let shifted = ScrollDelta::Lines(gpui::point(3.0, 0.0));
        assert_eq!(wheel_lines(shifted, true, lh, 40), 3.0 * WHEEL_NOTCH_LINES);
        assert_eq!(wheel_lines(shifted, false, lh, 40), 0.0);
        let pixels = ScrollDelta::Pixels(gpui::point(px(40.), px(0.)));
        assert_eq!(wheel_lines(pixels, true, lh, 40), 2.0);
    }
}
