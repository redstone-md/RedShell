//! Native tmux integration through control mode (`tmux -C`).
//!
//! Each attached session owns a [`ControlClient`]. Every tmux window becomes
//! a RedShell tab and every tmux pane a [`TerminalView`] backed by an
//! external terminal instead of a PTY: output is routed from the control
//! stream straight into the pane's terminal, keys go back as
//! `send-keys -H`, and view sizes become `refresh-client -C` /
//! `resize-pane`. The tab's split layout follows tmux's window layout.
//!
//! The programs keep running in tmux, so closing a tab, quitting RedShell
//! or losing the connection only detaches; killing a window is explicit.
//! Native sessions open at exit are attached again on the next start (never
//! created again: a session that is gone is reported instead).
//!
//! This is a child module of `workspace` so it can manage tabs directly.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::StreamExt as _;
use parking_lot::Mutex;
use redshell_core::settings::MultiplexerKind;
use redshell_remote::{
    AttachMode, ControlClient, ControlEvent, ControlWindow, GENERATED_SESSION_PREFIX, Layout, LayoutContent,
    MuxSession, NativeRef,
};
use redshell_terminal::{ExternalIo, GridSize};

use super::*;
use crate::terminal_view::ExternalBackend;

/// Scrollback captured from tmux when a pane is first shown.
const CAPTURE_HISTORY: usize = 2000;
/// Separates the target key and the session name in picker ids.
const ID_SEP: char = '\u{1f}';

/// Pane sizes the views want, plus what is needed to turn them into tmux
/// window sizes. Shared with the pane I/O objects (resizes come from paint).
#[derive(Default)]
struct Sizing {
    layouts: HashMap<u32, Layout>,
    pane_window: HashMap<u32, u32>,
    wanted: HashMap<u32, (u16, u16)>,
    /// Panes whose view was closed; they are not re-created on layout changes.
    closed: HashSet<u32>,
}

/// The [`ExternalIo`] of one native pane.
struct PaneIo {
    client: Arc<ControlClient>,
    pane: u32,
    sizing: Arc<Mutex<Sizing>>,
}

impl ExternalIo for PaneIo {
    fn write(&self, bytes: &[u8]) {
        self.client.send_input(self.pane, bytes);
    }

    fn resize(&self, size: GridSize) {
        let mut sizing = self.sizing.lock();
        sizing.wanted.insert(self.pane, (size.cols, size.rows));
        let Some(window) = sizing.pane_window.get(&self.pane).copied() else { return };
        let Some(layout) = sizing.layouts.get(&window) else { return };
        let (cols, rows) = layout.window_size_for(&sizing.wanted);
        self.client.resize_window(window, cols, rows);
        if layout.panes().len() > 1 {
            self.client.resize_pane(self.pane, size.cols, size.rows);
        }
    }

    fn close(&self) {
        self.sizing.lock().closed.insert(self.pane);
        self.client.detach_pane(self.pane);
    }
}

struct NativeWindow {
    tab: usize,
    name: String,
    layout: Layout,
    panes: HashMap<u32, Entity<TerminalView>>,
}

struct NativeSession {
    id: usize,
    key: String,
    name: String,
    client: Arc<ControlClient>,
    sizing: Arc<Mutex<Sizing>>,
    windows: HashMap<u32, NativeWindow>,
    /// Windows the user detached from; they stay in tmux but get no tab.
    hidden: HashSet<u32>,
    _pump: Task<()>,
}

/// A native attach that is still connecting.
struct PendingAttach {
    native: NativeRef,
    /// Saved panes of the session being restored; they stay in the open-tab
    /// list until the attach succeeds or fails.
    restored: Vec<SessionId>,
}

/// Natively attached tmux sessions of one workspace window.
#[derive(Default)]
pub(super) struct NativeState {
    sessions: Vec<NativeSession>,
    pending: Vec<PendingAttach>,
    next_id: usize,
}

impl NativeState {
    /// `true` while a session is still connecting.
    pub(super) fn is_attaching(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Saved panes of the sessions being restored.
    pub(super) fn pending_sessions(&self) -> impl Iterator<Item = SessionId> + '_ {
        self.pending.iter().flat_map(|p| p.restored.iter().copied())
    }

    fn take_pending(&mut self, native: &NativeRef) -> Option<PendingAttach> {
        let i = self.pending.iter().position(|p| p.native == *native)?;
        Some(self.pending.remove(i))
    }

    fn index(&self, id: usize) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    /// Session index and tmux window shown in tab `tab_id`.
    fn find_tab(&self, tab_id: usize) -> Option<(usize, u32)> {
        self.sessions
            .iter()
            .enumerate()
            .find_map(|(i, s)| s.windows.iter().find(|(_, w)| w.tab == tab_id).map(|(id, _)| (i, *id)))
    }

    /// Session index and tmux pane behind a view.
    fn find_view(&self, view: EntityId) -> Option<(usize, u32)> {
        self.sessions.iter().enumerate().find_map(|(i, s)| {
            s.windows.values().flat_map(|w| &w.panes).find(|(_, v)| v.entity_id() == view).map(|(p, _)| (i, *p))
        })
    }
}

/// What a new native pane view needs, detached from `&mut self`.
#[derive(Clone)]
struct PaneFactory {
    client: Arc<ControlClient>,
    sizing: Arc<Mutex<Sizing>>,
    key: String,
    session: String,
    window_name: String,
}

fn split_id(id: &str) -> Option<(&str, &str)> {
    id.split_once(ID_SEP)
}

impl Workspace {
    // ----- attaching -------------------------------------------------------------

    /// Attaches `session` on target `key` (`local` or `ssh:<host>`) natively,
    /// creating it when missing.
    pub(super) fn attach_native(&mut self, key: &str, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        let native = NativeRef { key: key.to_owned(), session: session.to_owned() };
        self.connect_native(native, AttachMode::AttachOrCreate, Vec::new(), window, cx);
    }

    /// Attaches a session that was open at exit again; `restored` are its
    /// saved panes. The session is not created when it is gone.
    pub(super) fn restore_native(
        &mut self,
        native: NativeRef,
        restored: Vec<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connect_native(native, AttachMode::Attach, restored, window, cx);
    }

    fn connect_native(
        &mut self,
        native: NativeRef,
        mode: AttachMode,
        restored: Vec<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = self.native.sessions.iter().find(|s| s.key == native.key && s.name == native.session) {
            let first = s.windows.values().map(|w| w.tab).min();
            if let Some(i) = first.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
                self.activate(i, window, cx);
            }
            return;
        }
        if let Some(pending) = self.native.pending.iter_mut().find(|p| p.native == native) {
            pending.restored.extend(restored);
            return;
        }
        let client = match cx.global::<AppState>().mux_client(&native.key) {
            Some(client) if client.mux.kind() == MultiplexerKind::Tmux => client,
            Some(_) => {
                let reason = format!("{} uses screen", native.key);
                let title = "Opening sessions as tabs needs tmux".into();
                return self.native_failed(&native, title, reason, window, cx);
            }
            None => {
                let reason = format!("{} is no longer configured", native.key);
                return self.native_failed(&native, format!("Could not attach {}", native.session), reason, window, cx);
            }
        };
        let target = client.target;
        let label = target.label();
        self.toasts.push(ToastKind::Info, format!("Attaching {} on {label}…", native.session), None);
        let name = native.session.clone();
        let task = cx.background_executor().spawn(async move {
            let client = ControlClient::connect(&target, &name, mode)?;
            let windows = client.list_windows()?;
            Ok::<_, anyhow::Error>((client, windows))
        });
        self.native.pending.push(PendingAttach { native: native.clone(), restored });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok((client, windows)) => {
                    this.native.take_pending(&native);
                    this.native_connected(native.key, native.session, client, windows, window, cx);
                }
                Err(err) => {
                    let title = format!("Could not attach {}", native.session);
                    this.native_failed(&native, title, format!("{err:#}"), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reports a failed attach. Saved panes of a session that could not be
    /// restored are dropped, and the window keeps at least one tab (while
    /// restoring, `Workspace::new` sees to that).
    fn native_failed(
        &mut self,
        native: &NativeRef,
        title: String,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.native.take_pending(native);
        self.toasts.push(ToastKind::Error, title, Some(detail));
        if self.tabs.is_empty() && !self.restoring {
            self.open_default_tab(window, cx);
        }
        self.persist(window, cx);
        cx.notify();
    }

    fn native_connected(
        &mut self,
        key: String,
        name: String,
        client: ControlClient,
        windows: Vec<ControlWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.native.next_id;
        self.native.next_id += 1;
        let client = Arc::new(client);
        let pump = Self::native_pump(id, &client, window, cx);
        self.native.sessions.push(NativeSession {
            id,
            key,
            name,
            client,
            sizing: Arc::default(),
            windows: HashMap::new(),
            hidden: HashSet::new(),
            _pump: pump,
        });
        let focus = windows.iter().any(|w| w.active);
        for w in windows {
            if let Some(layout) = Layout::parse(&w.layout) {
                self.sync_native_window(id, w.id, Some(w.name), layout, w.active || !focus, window, cx);
            }
        }
    }

    /// Bridges the client's notifications into the UI.
    fn native_pump(id: usize, client: &Arc<ControlClient>, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let source = client.events().clone();
        std::thread::Builder::new()
            .name("redshell-tmux-events".into())
            .spawn(move || {
                for ev in source.iter() {
                    let last = matches!(ev, ControlEvent::Exit(_));
                    if tx.unbounded_send(ev).is_err() || last {
                        break;
                    }
                }
            })
            .ok();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.native_event(id, ev, window, cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn native_event(&mut self, id: usize, ev: ControlEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(si) = self.native.index(id) else { return };
        let session = &mut self.native.sessions[si];
        match ev {
            ControlEvent::WindowAdd(w) => {
                if !session.windows.contains_key(&w) && !session.hidden.contains(&w) {
                    self.fetch_native_window(id, w, true, window, cx);
                }
            }
            ControlEvent::LayoutChange { window: w, layout, .. } => {
                if session.windows.contains_key(&w) {
                    if let Some(layout) = Layout::parse(&layout) {
                        self.sync_native_window(id, w, None, layout, false, window, cx);
                    }
                } else if !session.hidden.contains(&w) {
                    self.fetch_native_window(id, w, false, window, cx);
                }
            }
            ControlEvent::WindowClose(w) | ControlEvent::UnlinkedWindowClose(w) => {
                session.hidden.remove(&w);
                session.sizing.lock().layouts.remove(&w);
                if let Some(nw) = session.windows.remove(&w)
                    && let Some(i) = self.tabs.iter().position(|t| t.id == nw.tab)
                {
                    self.remove_tab(i, window, cx);
                }
            }
            ControlEvent::WindowRenamed { window: w, name } => {
                if let Some(nw) = session.windows.get_mut(&w) {
                    nw.name = name.clone();
                    for v in nw.panes.values() {
                        v.update(cx, |v, cx| {
                            v.custom_title = Some(name.clone());
                            cx.notify();
                        });
                    }
                }
            }
            ControlEvent::WindowPaneChanged { window: w, pane } => {
                let view = session.windows.get(&w).and_then(|nw| Some((nw.tab, nw.panes.get(&pane)?.clone())));
                if let Some((tab_id, view)) = view
                    && let Some(ti) = self.tabs.iter().position(|t| t.id == tab_id)
                    && self.tabs[ti].views().contains(&view)
                {
                    self.tabs[ti].active = view;
                    if ti == self.active {
                        self.activate(ti, window, cx);
                    }
                }
            }
            ControlEvent::SessionRenamed { name } => session.name = name,
            ControlEvent::Exit(reason) => {
                let session = self.native.sessions.remove(si);
                self.toasts.push(ToastKind::Info, format!("tmux session {} detached", session.name), reason);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Looks up a window (name and layout) and shows it.
    fn fetch_native_window(&mut self, id: usize, w: u32, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(si) = self.native.index(id) else { return };
        let client = self.native.sessions[si].client.clone();
        let task = cx.background_executor().spawn(async move { client.window(w) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(info)) = task.await else { return };
            let Some(layout) = Layout::parse(&info.layout) else { return };
            this.update_in(cx, |this, window, cx| {
                this.sync_native_window(id, w, Some(info.name), layout, focus, window, cx);
            })
            .ok();
        })
        .detach();
    }

    // ----- windows ↔ tabs -----------------------------------------------------------

    /// Creates or updates the tab of tmux window `w` to match `layout`.
    #[allow(clippy::too_many_arguments)]
    fn sync_native_window(
        &mut self,
        id: usize,
        w: u32,
        name: Option<String>,
        layout: Layout,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(si) = self.native.index(id) else { return };
        let session = &mut self.native.sessions[si];
        if session.hidden.contains(&w) {
            return;
        }
        let closed = {
            let mut sizing = session.sizing.lock();
            sizing.layouts.insert(w, layout.clone());
            for p in layout.panes() {
                sizing.pane_window.insert(p, w);
            }
            sizing.closed.clone()
        };
        let existing = session.windows.get_mut(&w);
        let tab_index = existing.as_ref().map(|nw| self.tabs.iter().position(|t| t.id == nw.tab));
        let (old, window_name) = match (existing, tab_index) {
            (Some(nw), Some(Some(_))) => {
                if let Some(n) = name {
                    nw.name = n;
                }
                if nw.layout.same_shape(&layout) {
                    nw.layout = layout;
                    return;
                }
                nw.layout = layout.clone();
                (std::mem::take(&mut nw.panes), nw.name.clone())
            }
            (Some(_), _) => {
                // The tab was closed some other way: treat it as detached.
                session.windows.remove(&w);
                session.hidden.insert(w);
                return;
            }
            (None, _) => (HashMap::new(), name.unwrap_or_else(|| format!("@{w}"))),
        };

        let factory = PaneFactory {
            client: session.client.clone(),
            sizing: session.sizing.clone(),
            key: session.key.clone(),
            session: session.name.clone(),
            window_name: window_name.clone(),
        };
        let mut panes = HashMap::new();
        let root = self.native_tree(&factory, &layout, &old, &closed, &mut panes, window, cx);
        for (p, v) in &old {
            if !panes.contains_key(p) {
                self.finish_view(v, window, cx);
            }
        }

        let session = &mut self.native.sessions[si];
        match (root, tab_index.flatten()) {
            (Some(root), Some(ti)) => {
                if let Some(nw) = session.windows.get_mut(&w) {
                    nw.panes = panes;
                }
                let tab = &mut self.tabs[ti];
                tab.root = root;
                if !tab.views().contains(&tab.active) {
                    tab.active = tab.views()[0].clone();
                }
                self.activate(if focus { ti } else { self.active }, window, cx);
            }
            (Some(root), None) => {
                let tab_id = self.next_tab_id;
                self.next_tab_id += 1;
                let active = root.leaves()[0].clone();
                session.windows.insert(w, NativeWindow { tab: tab_id, name: window_name, layout, panes });
                self.tabs.push(Tab { id: tab_id, root, active, name: None });
                let index = self.tabs.len() - 1;
                self.activate(if focus { index } else { self.active }, window, cx);
                self.persist(window, cx);
            }
            (None, Some(ti)) => {
                // Every pane of the window was closed here: detach from it.
                session.windows.remove(&w);
                session.hidden.insert(w);
                self.remove_tab(ti, window, cx);
            }
            (None, None) => {}
        }
    }

    /// Builds the split tree of a tmux layout, reusing existing views.
    #[allow(clippy::too_many_arguments)]
    fn native_tree(
        &mut self,
        factory: &PaneFactory,
        layout: &Layout,
        old: &HashMap<u32, Entity<TerminalView>>,
        closed: &HashSet<u32>,
        out: &mut HashMap<u32, Entity<TerminalView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panes> {
        let (axis, children) = match &layout.content {
            LayoutContent::Pane(p) => {
                if closed.contains(p) {
                    return None;
                }
                let view = match old.get(p) {
                    Some(v) => v.clone(),
                    None => self.native_view(factory, *p, (layout.width, layout.height), window, cx),
                };
                out.insert(*p, view.clone());
                return Some(PaneNode::Leaf(view));
            }
            LayoutContent::Columns(c) => (Axis::Horizontal, c),
            LayoutContent::Rows(c) => (Axis::Vertical, c),
        };
        let mut nodes = Vec::new();
        let mut sizes = Vec::new();
        for l in children {
            if let Some(node) = self.native_tree(factory, l, old, closed, out, window, cx) {
                nodes.push(node);
                sizes.push(f32::from(if axis == Axis::Horizontal { l.width } else { l.height }).max(1.0));
            }
        }
        // Children keep tmux's proportions.
        let total: f32 = sizes.iter().sum();
        match nodes.len() {
            0 => None,
            1 => nodes.pop(),
            _ => Some(PaneNode::Split { axis, children: nodes, ratios: sizes.iter().map(|s| s / total).collect() }),
        }
    }

    fn native_view(
        &mut self,
        factory: &PaneFactory,
        pane: u32,
        size: (u16, u16),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let io = Arc::new(PaneIo { client: factory.client.clone(), pane, sizing: factory.sizing.clone() });
        let client = factory.client.clone();
        let backend = ExternalBackend {
            io,
            size: Some(size),
            connect: Box::new(move |feed| {
                let sink = Box::new(move |bytes: &[u8]| {
                    feed.feed(bytes);
                });
                if let Err(err) = client.attach_pane(pane, CAPTURE_HISTORY, sink) {
                    log::warn!("tmux pane %{pane}: {err:#}");
                }
            }),
        };
        let native = NativeRef { key: factory.key.clone(), session: factory.session.clone() };
        let profile = LaunchProfile {
            id: native.to_string(),
            name: factory.window_name.clone(),
            kind: LaunchKind::Multiplexer,
            description: format!("tmux {} on {}", factory.session, factory.client.target_label()),
            available: true,
            // No local process: a restored tab attaches its session instead.
            command: CommandSpec::default(),
        };
        let title = factory.window_name.clone();
        let view = cx.new(|cx| {
            let mut v = TerminalView::with_backend(LaunchRequest::new(profile), Some(backend), window, cx);
            v.custom_title = Some(title);
            v
        });
        self.adopt_view(view, window, cx)
    }

    // ----- closing & splitting ----------------------------------------------------------

    /// Handles closing a native tab: asks whether to detach (default) or
    /// kill the tmux window. Returns `false` for ordinary tabs.
    pub(super) fn native_request_close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(index) else { return false };
        let tab_id = tab.id;
        let Some((si, w)) = self.native.find_tab(tab_id) else { return false };
        if cx.global::<AppState>().settings.safety.confirm_close_tab == ConfirmPolicy::Never {
            self.native_close(tab_id, false, window, cx);
            return true;
        }
        let session = &self.native.sessions[si];
        let name = session.windows.get(&w).map(|nw| nw.name.clone()).unwrap_or_default();
        let body = format!(
            "Detach keeps the window running in tmux session “{}” on {}, ready to open again. \
             Kill closes the window: every program in it will be stopped.",
            session.name,
            session.client.target_label()
        );
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Close tmux window “{name}”?"),
                body,
                "Detach",
                ConfirmAction::DetachNative(tab_id),
                None,
                window,
                cx,
            )
            .with_alternative("Kill window", ConfirmAction::KillNative(tab_id))
        });
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_overlay(window, cx);
            if let ConfirmEvent::Confirmed(action) = ev {
                this.on_confirmed(action.clone(), window, cx);
            }
        });
        self.set_overlay(Overlay::Confirm(dialog), Some(sub), window, cx);
        true
    }

    /// Closes native tab `tab_id`, killing its tmux window when `kill`.
    pub(super) fn native_close(&mut self, tab_id: usize, kill: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((si, w)) = self.native.find_tab(tab_id) else { return };
        let session = &mut self.native.sessions[si];
        if kill {
            session.client.kill_window(w);
        }
        session.windows.remove(&w);
        session.hidden.insert(w);
        session.sizing.lock().layouts.remove(&w);
        if session.windows.is_empty() {
            // Nothing left to show: detach; the session lives on in tmux.
            session.client.detach();
            self.native.sessions.remove(si);
        }
        if let Some(i) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.remove_tab(i, window, cx);
        }
    }

    /// Splits a native pane in tmux; the new pane arrives with the layout
    /// change. Returns `false` when the active pane is not native.
    pub(super) fn native_split(&mut self, side_by_side: bool) -> bool {
        let Some(view) = self.active_view() else { return false };
        let Some((si, pane)) = self.native.find_view(view.entity_id()) else { return false };
        self.native.sessions[si].client.split_pane(pane, side_by_side);
        true
    }

    /// Opens a new window in the tmux session of native pane `view`; its
    /// tab arrives with the window. Returns `false` when `view` is not native.
    pub(super) fn native_new_window(&self, view: EntityId) -> bool {
        let Some((si, _)) = self.native.find_view(view) else { return false };
        self.native.sessions[si].client.new_window();
        true
    }

    // ----- picker ---------------------------------------------------------------------

    /// Opens the "attach natively" picker: local sessions right away, SSH
    /// hosts as their listings arrive.
    pub(super) fn open_native_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        let targets: Vec<(String, String)> = state
            .mux_targets()
            .into_iter()
            .filter(|(key, _)| state.mux_client(key).is_some_and(|c| c.mux.kind() == MultiplexerKind::Tmux))
            .collect();
        let local = state.local_mux();
        let local_sessions = if local.locally_available() && local.mux.kind() == MultiplexerKind::Tmux {
            local.sessions().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut items = Vec::new();
        for (key, label) in &targets {
            if key == "local" {
                items.extend(local_sessions.iter().map(|s| native_item(key, label, s)));
            }
            items.push(new_session_item(key, label));
        }
        self.open_picker(
            PickerKind::NativeMux,
            "Open tmux session as tabs",
            "Session or host…",
            items.clone(),
            None,
            window,
            cx,
        );
        let Some(Overlay::Picker(picker)) = &self.overlay else { return };
        let picker = picker.downgrade();

        let remotes: Vec<_> = targets
            .into_iter()
            .filter(|(key, _)| key != "local")
            .filter_map(|(key, label)| Some((cx.global::<AppState>().mux_client(&key)?, key, label)))
            .collect();
        if remotes.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let handles: Vec<_> = remotes
                .into_iter()
                .map(|(client, key, label)| std::thread::spawn(move || (key, label, client.sessions())))
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let listings = task.await;
            let mut all = items;
            for (key, label, sessions) in listings {
                let at = all.iter().position(|i| i.id == format!("{key}{ID_SEP}")).unwrap_or(all.len());
                let found: Vec<_> = sessions.unwrap_or_default().iter().map(|s| native_item(&key, &label, s)).collect();
                all.splice(at..at, found);
            }
            picker.update(cx, |p, cx| p.set_items(all, cx)).ok();
        })
        .detach();
    }

    /// A picker item was chosen.
    pub(super) fn native_pick(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, session)) = split_id(id) else { return };
        let session = if session.is_empty() {
            format!("{GENERATED_SESSION_PREFIX}{}", chrono::Local::now().format("%H%M%S"))
        } else {
            session.to_owned()
        };
        self.attach_native(key, &session, window, cx);
    }
}

fn native_item(key: &str, label: &str, s: &MuxSession) -> PickerItem {
    PickerItem {
        id: format!("{key}{ID_SEP}{}", s.name),
        icon: Some(IconName::LayoutGrid),
        title: s.name.clone(),
        subtitle: format!(
            "{label} · {} window{}{}",
            s.windows,
            if s.windows == 1 { "" } else { "s" },
            if s.attached { " · attached" } else { "" }
        ),
        keywords: "tmux native control".into(),
        ..Default::default()
    }
}

fn new_session_item(key: &str, label: &str) -> PickerItem {
    PickerItem {
        id: format!("{key}{ID_SEP}"),
        icon: Some(IconName::Plus),
        title: format!("New tmux session on {label}"),
        subtitle: "Creates a session and opens it as tabs".into(),
        keywords: "tmux native create".into(),
        dimmed: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_ids_round_trip() {
        let s = MuxSession { name: "work: 1".into(), windows: 2, attached: true, created: None };
        let item = native_item("ssh:box", "box", &s);
        assert_eq!(split_id(&item.id), Some(("ssh:box", "work: 1")));
        assert!(item.subtitle.contains("2 windows · attached"));
        assert_eq!(split_id(&new_session_item("local", "here").id), Some(("local", "")));
    }
}
