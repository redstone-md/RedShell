//! The window's root view: tabs, split panes, sidebar, status bar and every
//! overlay (palette, search, settings, multiplexer manager, confirmations).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EntityId, FocusHandle, Focusable, FontWeight, MouseButton, ObjectFit,
    SharedString, Subscription, Task, Window, WindowAppearance, div, img, px,
};
use redshell_core::settings::{ConfirmPolicy, TabBarPosition};
use redshell_core::{AppEvent, CommandSpec, LaunchKind, LaunchProfile, SessionId};
use redshell_history::SessionRecord;
use redshell_plugin::PluginAction;
use redshell_remote::MuxSession;
use redshell_ui::{
    ActiveTheme, Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, Kbd,
    ListItem, Modal, TextInput, ThemeExt, ToastAction, ToastKind, Toasts, Tooltip, alpha, modal_header,
};

use crate::commands::{COMMANDS, CommandTarget, key_for, keymap, register_actions};
use crate::confirm::{ConfirmAction, ConfirmDialog, ConfirmEvent, HistoryList};
use crate::mux_view::{MuxEvent, MuxManager};
use crate::panes::{Axis, PaneNode, divider_positions};
use crate::picker::{ItemAction, Picker, PickerEvent, PickerItem, PickerKind};
use crate::search::{SearchEvent, SessionSearch, human_bytes};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::state::{AppState, after_settings_change, apply_theme, update_settings};
use crate::terminal_view::{LaunchRequest, TerminalView, TerminalViewEvent};

#[path = "tmux_native.rs"]
mod tmux_native;

/// Maximum scrollback replayed into a restored tab.
const MAX_PRELUDE: usize = 4 * 1024 * 1024;

/// Split layout of one tab.
pub type Panes = PaneNode<Entity<TerminalView>>;

/// Drag payload of a split divider (see [`Workspace::render_panes`]).
#[derive(Debug, Clone)]
struct DividerDrag {
    tab: usize,
    path: Vec<usize>,
    divider: usize,
}

/// Drag payload of a tab in the tab bar; also renders the drag preview.
#[derive(Debug, Clone)]
struct DraggedTab {
    id: usize,
    icon: IconName,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .max_w(px(240.))
            .px(px(10.))
            .rounded(t.radius_md())
            .border_1()
            .border_color(ui.ring)
            .bg(ui.background)
            .shadow_lg()
            .opacity(0.9)
            .font_family(t.ui_font.clone())
            .text_size(t.text_sm())
            .text_color(ui.foreground)
            .child(Icon::new(self.icon).color(ui.primary))
            .child(div().whitespace_nowrap().text_ellipsis().child(self.title.clone()))
    }
}

/// Moves `items[from]` to index `to` (the item ends up where `to` was).
fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from == to || from >= items.len() || to >= items.len() {
        return;
    }
    let item = items.remove(from);
    items.insert(to, item);
}

/// Invisible view shown while dragging a divider.
struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

pub struct Tab {
    pub id: usize,
    pub root: Panes,
    pub active: Entity<TerminalView>,
}

impl Tab {
    pub fn views(&self) -> Vec<Entity<TerminalView>> {
        self.root.leaves()
    }
}

enum Overlay {
    Picker(Entity<Picker>),
    Search(Entity<SessionSearch>),
    Confirm(Entity<ConfirmDialog>),
    Settings(Entity<SettingsView>),
    Mux(Entity<MuxManager>),
    Rename(Entity<TextInput>, usize),
    Plugins,
}

pub struct Workspace {
    focus: FocusHandle,
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: usize,
    overlay: Option<Overlay>,
    overlay_sub: Option<Subscription>,
    preview_theme: Option<String>,
    toasts: Toasts,
    allow_close: bool,
    /// Set while saved tabs are being reopened, so each reopened tab doesn't
    /// rewrite the (still incomplete) open-tab list.
    restoring: bool,
    /// Id of the tab shown last time [`Self::activate`] ran.
    shown_tab: Option<usize>,
    mux_cache: Vec<MuxSession>,
    recent: Vec<SessionRecord>,
    appearance: WindowAppearance,
    view_subs: HashMap<EntityId, Subscription>,
    /// When each view was created: output right after that (a replayed
    /// scrollback, the first prompt) is not "new activity".
    born: HashMap<EntityId, Instant>,
    native: tmux_native::NativeState,
    ticks: u64,
    _tick: Task<()>,
}

fn needs_confirm(policy: ConfirmPolicy, running: bool) -> bool {
    match policy {
        ConfirmPolicy::Always => true,
        ConfirmPolicy::Running => running,
        ConfirmPolicy::Never => false,
    }
}

impl Workspace {
    pub fn new(restore: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() {
                    break;
                }
            }
        });

        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |ws, cx| ws.should_close(window, cx)).unwrap_or(true)
        });

        let mut this = Self {
            focus,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            overlay: None,
            overlay_sub: None,
            preview_theme: None,
            toasts: Toasts::default(),
            allow_close: false,
            restoring: false,
            shown_tab: None,
            mux_cache: Vec::new(),
            recent: Vec::new(),
            appearance: window.appearance(),
            view_subs: HashMap::new(),
            born: HashMap::new(),
            native: Default::default(),
            ticks: 0,
            _tick: tick,
        };

        if restore {
            this.restore_tabs(window, cx);
        }
        if let Some(id) = cx.global_mut::<AppState>().pending_recording.take() {
            this.open_recording(id, false, window, cx);
        }
        if this.tabs.is_empty() {
            let profile = cx.global::<AppState>().new_local_profile(None);
            this.open(LaunchRequest::new(profile), window, cx);
        }
        let problems = cx.global::<AppState>().problems.clone();
        for p in problems {
            this.toasts.push(ToastKind::Error, "Configuration problem", Some(p));
        }
        this.refresh_sidebar_data(cx);
        this
    }

    // ----- tabs & panes --------------------------------------------------------

    fn make_view(
        &mut self,
        request: LaunchRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let view = cx.new(|cx| TerminalView::new(request, window, cx));
        self.adopt_view(view, window, cx)
    }

    /// Subscribes to a new view and announces its session.
    fn adopt_view(
        &mut self,
        view: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let sub = cx.subscribe_in(&view, window, Self::on_view_event);
        self.view_subs.insert(view.entity_id(), sub);
        self.born.insert(view.entity_id(), Instant::now());
        let (session, profile, title) = {
            let v = view.read(cx);
            (v.session, v.profile.id.clone(), v.title())
        };
        cx.global_mut::<AppState>().emit(AppEvent::SessionStarted { session, profile, title });
        view
    }

    pub fn open(&mut self, request: LaunchRequest, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.make_view(request, window, cx);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let insert_at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(insert_at, Tab { id, root: PaneNode::Leaf(view.clone()), active: view.clone() });
        self.activate(insert_at, window, cx);
        self.persist(window, cx);
    }

    pub fn open_profile(&mut self, mut profile: LaunchProfile, window: &mut Window, cx: &mut Context<Self>) {
        if !profile.available {
            match install_command(&profile.description) {
                Some(cmd) => self.toasts.push_with_action(
                    ToastKind::Error,
                    format!("{} is not installed", profile.name),
                    Some(format!("Install it with: {cmd}")),
                    Some(ToastAction::copy(cmd)),
                ),
                None => self.toasts.push(
                    ToastKind::Error,
                    format!("{} is not available", profile.name),
                    Some(profile.description.clone()),
                ),
            }
            cx.notify();
            return;
        }
        // Agents and shells start in the directory of the current tab.
        if matches!(profile.kind, LaunchKind::Agent | LaunchKind::Shell) && profile.command.cwd.is_none() {
            profile.command.cwd = self.active_view().and_then(|v| v.read(cx).current_dir());
        }
        self.open(LaunchRequest::new(profile), window, cx);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let previous = self.shown_tab;
        self.active = index.min(self.tabs.len() - 1);
        self.shown_tab = Some(self.tabs[self.active].id);
        // Only the focused pane of the visible tab counts as "active": every
        // other pane is dimmed, and output in it raises the activity marker.
        // Output the user could see (in the tab being shown or the one being
        // left) is not "new activity".
        for (i, tab) in self.tabs.iter().enumerate() {
            let visible = i == self.active;
            for v in tab.views() {
                let active = visible && v == tab.active;
                v.update(cx, |v, _| {
                    v.active_in_tab = active;
                    if visible || Some(tab.id) == previous {
                        v.has_activity = false;
                    }
                });
            }
        }
        if self.overlay.is_none() {
            let view = self.tabs[self.active].active.clone();
            view.update(cx, |v, cx| {
                v.focus(window);
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Clicking bare chrome (tab bar, sidebar, status bar) focuses the root,
    /// which has no keyboard handling of its own; hand focus back to whatever
    /// should have the keyboard.
    fn on_root_mouse_up(&mut self, _: &gpui::MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) {
            self.restore_focus(window, cx);
        }
    }

    /// Focuses the open overlay, or else the active pane.
    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = match &self.overlay {
            Some(Overlay::Picker(p)) => p.focus_handle(cx),
            Some(Overlay::Search(s)) => s.focus_handle(cx),
            Some(Overlay::Confirm(c)) => c.focus_handle(cx),
            Some(Overlay::Settings(s)) => s.focus_handle(cx),
            Some(Overlay::Mux(m)) => m.focus_handle(cx),
            Some(Overlay::Rename(input, _)) => input.focus_handle(cx),
            Some(Overlay::Plugins) => return,
            None => match self.active_view() {
                Some(v) => v.focus_handle(cx),
                None => return,
            },
        };
        window.focus(&handle);
    }

    /// Makes the pane holding keyboard focus the active pane of its tab, so
    /// commands act on the pane the user is typing into even if the focus
    /// change has not been observed yet.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let focused = tab.views().into_iter().find(|v| v.focus_handle(cx).contains_focused(window, cx));
        if let Some(view) = focused
            && view != tab.active
        {
            tab.active = view;
            self.activate(self.active, window, cx);
        }
    }

    /// Index of the tab with the stable id `id` (indices shift on reorder/close).
    fn tab_index(&self, id: usize) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Drops the tab `from` onto the tab `to` (drag-to-reorder).
    fn move_tab(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(f), Some(t)) = (self.tab_index(from), self.tab_index(to)) else { return };
        if f == t {
            return;
        }
        let active = self.tabs[self.active].id;
        move_item(&mut self.tabs, f, t);
        self.active = self.tab_index(active).unwrap_or(0);
        self.persist(window, cx);
        cx.notify();
    }

    fn activate_tab_id(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.tab_index(id) {
            self.activate(i, window, cx);
        }
    }

    pub fn active_view(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.get(self.active).map(|t| &t.active)
    }

    fn tab_title(tab: &Tab, cx: &App) -> String {
        tab.active.read(cx).title()
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_split(axis == Axis::Horizontal) {
            return;
        }
        let Some(current) = self.active_view().cloned() else { return };
        let (profile, cwd) = {
            let v = current.read(cx);
            (v.profile.clone(), v.current_dir())
        };
        let mut profile =
            if profile.kind == LaunchKind::Shell { profile } else { cx.global::<AppState>().default_profile() };
        if cwd.is_some() {
            profile.command.cwd = cwd;
        }
        let view = self.make_view(LaunchRequest::new(profile), window, cx);
        let tab = &mut self.tabs[self.active];
        tab.root.split(&current, view.clone(), axis);
        tab.active = view;
        self.activate(self.active, window, cx);
        self.persist(window, cx);
    }

    fn focus_pane(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let views = tab.views();
        if views.len() < 2 {
            return;
        }
        let pos = views.iter().position(|v| *v == tab.active).unwrap_or(0) as isize;
        tab.active = views[((pos + delta).rem_euclid(views.len() as isize)) as usize].clone();
        self.activate(self.active, window, cx);
    }

    fn remove_view(&mut self, view_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab_index) = self.tabs.iter().position(|t| t.views().iter().any(|v| v.entity_id() == view_id)) else {
            return;
        };
        let views = self.tabs[tab_index].views();
        if views.len() == 1 {
            self.remove_tab(tab_index, window, cx);
            return;
        }
        let Some(view) = views.into_iter().find(|v| v.entity_id() == view_id) else { return };
        self.finish_view(&view, cx);
        let tab = &mut self.tabs[tab_index];
        tab.root.remove(&view);
        if tab.active.entity_id() == view_id {
            tab.active = tab.views()[0].clone();
        }
        self.activate(self.active, window, cx);
        self.persist(window, cx);
    }

    fn finish_view(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        view.read(cx).kill();
        self.view_subs.remove(&view.entity_id());
        self.born.remove(&view.entity_id());
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        for v in tab.views() {
            self.finish_view(&v, cx);
        }
        self.refresh_sidebar_data(cx);
        if self.tabs.is_empty() {
            // The last tab never takes the window down with it.
            let profile = cx.global::<AppState>().new_local_profile(None);
            self.open(LaunchRequest::new(profile), window, cx);
            return;
        }
        let next = if self.active > index || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(next, window, cx);
        self.persist(window, cx);
    }

    fn restart_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.active_view().cloned() else { return };
        let (profile, session, read_only) = {
            let v = old.read(cx);
            (v.profile.clone(), v.session, v.read_only)
        };
        // Recordings and native tmux panes have no local process to restart.
        if read_only || profile.command.program.is_empty() {
            return;
        }
        old.read(cx).kill();
        let view = self.make_view(
            LaunchRequest { profile, session: Some(session), prelude: None, read_only: false },
            window,
            cx,
        );
        let tab = &mut self.tabs[self.active];
        tab.root.replace(&old, view.clone());
        tab.active = view;
        self.view_subs.remove(&old.entity_id());
        self.activate(self.active, window, cx);
    }

    // ----- closing (deliberately hard) -------------------------------------------

    fn request_close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_request_close(index, window, cx) {
            return;
        }
        let Some(tab) = self.tabs.get(index) else { return };
        let running = tab.views().iter().any(|v| v.read(cx).has_running_job());
        let alive = tab.views().iter().any(|v| v.read(cx).is_alive());
        let policy = cx.global::<AppState>().settings.safety.confirm_close_tab;
        if !needs_confirm(policy, running) || (!alive && policy != ConfirmPolicy::Always) {
            self.remove_tab(index, window, cx);
            return;
        }
        let title = Self::tab_title(tab, cx);
        let panes = tab.views().len();
        let body = format!(
            "{}{} The recording stays in your history and can be restored.",
            if running { "A program is still running and will be terminated." } else { "The shell session will end." },
            if panes > 1 { format!(" This closes {panes} panes.") } else { String::new() }
        );
        self.confirm(format!("Close “{title}”?"), body, "Close tab", ConfirmAction::CloseTab(tab.id), None, window, cx);
    }

    fn request_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if tab.views().len() == 1 {
            return self.request_close_tab(self.active, window, cx);
        }
        let view = tab.active.clone();
        let running = view.read(cx).has_running_job();
        if !needs_confirm(cx.global::<AppState>().settings.safety.confirm_close_tab, running) {
            return self.remove_view(view.entity_id(), window, cx);
        }
        let title = view.read(cx).title();
        self.confirm(
            format!("Close pane “{title}”?"),
            "The session ends; its history is kept.",
            "Close pane",
            ConfirmAction::ClosePane(view.entity_id()),
            None,
            window,
            cx,
        );
    }

    fn any_running(&self, cx: &App) -> bool {
        self.tabs.iter().flat_map(Tab::views).any(|v| v.read(cx).has_running_job())
    }

    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let safety = cx.global::<AppState>().settings.safety.clone();
        if !needs_confirm(safety.confirm_quit, self.any_running(cx)) {
            return self.quit(window, cx);
        }
        let sessions = self.tabs.iter().map(|t| t.views().len()).sum::<usize>();
        self.confirm(
            "Quit RedShell?",
            format!("{sessions} session(s) will end. Open tabs are restored next time, with their scrollback."),
            "Quit",
            ConfirmAction::Quit,
            safety.typed_confirmation,
            window,
            cx,
        );
    }

    /// Called by the platform when the window's close button is pressed.
    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.allow_close {
            return true;
        }
        let safety = cx.global::<AppState>().settings.safety.clone();
        if !needs_confirm(safety.confirm_close_window, self.any_running(cx)) {
            self.persist_closing_window(window, cx);
            return true;
        }
        self.confirm(
            "Close this window?",
            "All tabs in this window will end. They are restored the next time RedShell starts.",
            "Close window",
            ConfirmAction::CloseWindow,
            safety.typed_confirmation,
            window,
            cx,
        );
        false
    }

    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.persist(window, cx);
        cx.global_mut::<AppState>().emit(AppEvent::Quitting);
        if let Some(h) = &cx.global::<AppState>().history {
            h.flush();
        }
        self.allow_close = true;
        cx.quit();
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        label: &str,
        action: ConfirmAction,
        typed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = label.to_owned();
        let dialog = cx.new(|cx| ConfirmDialog::new(title, body, label, action.clone(), typed, window, cx));
        let sub = cx.subscribe_in(&dialog, window, move |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_overlay(window, cx);
            match ev {
                ConfirmEvent::Confirmed(action) => this.on_confirmed(action.clone(), window, cx),
                ConfirmEvent::Cancelled => {
                    if let ConfirmAction::DeleteSession { reopen, session } = &action {
                        this.reopen_history(reopen.clone(), Some(*session), window, cx);
                    }
                }
            }
        });
        self.set_overlay(Overlay::Confirm(dialog), Some(sub), cx);
    }

    fn on_confirmed(&mut self, action: ConfirmAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            ConfirmAction::CloseTab(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.remove_tab(i, window, cx);
                }
            }
            ConfirmAction::ClosePane(id) => self.remove_view(id, window, cx),
            ConfirmAction::CloseWindow => {
                self.allow_close = true;
                if cx.windows().len() <= 1 {
                    self.quit(window, cx);
                } else {
                    self.persist_closing_window(window, cx);
                    window.remove_window();
                }
            }
            ConfirmAction::Quit => self.quit(window, cx),
            ConfirmAction::DeleteSession { session, reopen } => {
                if let Some(h) = cx.global::<AppState>().history.clone() {
                    match h.delete_session(session) {
                        Ok(()) => self.toasts.push(ToastKind::Success, "Recording deleted", None),
                        Err(err) => {
                            self.toasts.push(ToastKind::Error, "Could not delete recording", Some(format!("{err:#}")))
                        }
                    }
                }
                self.refresh_sidebar_data(cx);
                self.reopen_history(reopen, None, window, cx);
            }
            ConfirmAction::DetachNative(tab) => self.native_close(tab, false, window, cx),
            ConfirmAction::KillNative(tab) => self.native_close(tab, true, window, cx),
            ConfirmAction::Paste(text) => {
                if let Some(v) = self.active_view().cloned() {
                    v.update(cx, |v, cx| {
                        v.paste(&text);
                        cx.notify();
                    });
                }
            }
            ConfirmAction::KillMux { target, session } => {
                if let Some(client) = cx.global::<AppState>().mux_client(&target) {
                    match client.kill(&session) {
                        Ok(()) => self.toasts.push(ToastKind::Success, format!("Killed {session}"), None),
                        Err(err) => {
                            self.toasts.push(ToastKind::Error, "Could not kill session", Some(format!("{err:#}")))
                        }
                    }
                }
                self.refresh_sidebar_data(cx);
            }
        }
    }

    // ----- persistence -----------------------------------------------------------

    fn live_session_ids(&self, cx: &App) -> Vec<SessionId> {
        self.tabs.iter().flat_map(Tab::views).filter(|v| !v.read(cx).read_only).map(|v| v.read(cx).session).collect()
    }

    /// Records the open tabs of every window, so they come back on restart.
    fn persist(&self, window: &Window, cx: &mut App) {
        if !self.restoring {
            self.persist_tabs(window, true, cx);
        }
    }

    /// Persists before this window goes away. The last window keeps its tabs
    /// (they come back on the next start, like quitting); closing one of
    /// several windows ends its sessions for good, so they are dropped from
    /// the open-tab list instead of reappearing next start.
    fn persist_closing_window(&self, window: &Window, cx: &mut App) {
        let last = cx.windows().len() <= 1;
        self.persist_tabs(window, last, cx);
    }

    fn persist_tabs(&self, window: &Window, include_self: bool, cx: &mut App) {
        let Some(history) = cx.global::<AppState>().history.clone() else { return };
        let mut ids = if include_self { self.live_session_ids(cx) } else { Vec::new() };
        let me = window.window_handle().window_id();
        for handle in cx.windows() {
            if handle.window_id() == me {
                continue;
            }
            if let Some(ws) = handle.downcast::<Workspace>()
                && let Ok(other) = ws.read(cx)
            {
                ids.extend(other.live_session_ids(cx));
            }
        }
        for v in self.tabs.iter().flat_map(Tab::views) {
            let v = v.read(cx);
            if let Some(cwd) = v.current_dir() {
                history.set_cwd(v.session, &cwd.display().to_string());
            }
        }
        if let Err(err) = history.set_open_tabs(&ids) {
            log::error!("persisting tabs: {err:#}");
        }
    }

    fn restore_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        if !state.settings.history.restore_tabs {
            return;
        }
        let Some(history) = state.history.clone() else { return };
        let replay = state.settings.history.restore_scrollback;
        let records = history.open_tabs().unwrap_or_default();
        self.restoring = true;
        for record in records {
            let mut profile = record.profile.clone();
            if profile.command.program.is_empty() {
                continue;
            }
            if profile.kind == LaunchKind::Shell
                && let Some(cwd) = record.cwd.as_ref().map(std::path::PathBuf::from).filter(|p| p.is_dir())
            {
                profile.command.cwd = Some(cwd);
            }
            // Multiplexers redraw themselves on attach; replaying would duplicate.
            let prelude =
                (replay && profile.kind != LaunchKind::Multiplexer).then(|| restore_prelude(&history, &record));
            self.open(LaunchRequest { profile, session: Some(record.id), prelude, read_only: false }, window, cx);
        }
        self.restoring = false;
        self.persist(window, cx);
    }

    fn open_recording(&mut self, id: SessionId, live: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = cx.global::<AppState>().history.clone() else { return };
        let Ok(Some(record)) = history.session(id) else { return };
        if live {
            let mut profile = record.profile.clone();
            if let Some(cwd) = record.cwd.as_ref().map(std::path::PathBuf::from).filter(|p| p.is_dir()) {
                profile.command.cwd = Some(cwd);
            }
            let prelude = Some(restore_prelude(&history, &record));
            self.open(LaunchRequest { profile, session: None, prelude, read_only: false }, window, cx);
        } else {
            let mut profile = record.profile.clone();
            profile.name = format!("⟲ {}", record.title);
            let bytes = history.load_output(id).unwrap_or_default();
            self.open(LaunchRequest { profile, session: Some(id), prelude: Some(bytes), read_only: true }, window, cx);
        }
    }

    // ----- events ----------------------------------------------------------------

    fn on_view_event(
        &mut self,
        view: &Entity<TerminalView>,
        ev: &TerminalViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = view.read(cx).session;
        match ev {
            TerminalViewEvent::Focused => {
                if let Some(ti) = self.tabs.iter().position(|t| t.views().contains(view))
                    && self.tabs[ti].active != *view
                {
                    self.tabs[ti].active = view.clone();
                    self.activate(ti, window, cx);
                }
            }
            TerminalViewEvent::TitleChanged => {
                let title = view.read(cx).title();
                cx.global_mut::<AppState>().emit(AppEvent::SessionTitleChanged { session, title });
            }
            TerminalViewEvent::CommandSubmitted(command) => {
                cx.global_mut::<AppState>().emit(AppEvent::CommandSubmitted { session, command: command.clone() });
            }
            TerminalViewEvent::Exited(code) => {
                cx.global_mut::<AppState>().emit(AppEvent::SessionExited { session, exit_code: *code });
            }
            TerminalViewEvent::Activity => {
                if self.born.get(&view.entity_id()).is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                    view.update(cx, |v, _| v.has_activity = false);
                }
            }
            TerminalViewEvent::Bell => {}
        }
        cx.notify();
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ticks += 1;
        if self.toasts.prune() {
            cx.notify();
        }
        let actions = cx.global::<AppState>().drain_plugin_actions();
        for (plugin, action) in actions {
            self.apply_plugin_action(&plugin, action, window, cx);
        }
        if self.ticks.is_multiple_of(4) {
            let changed = cx.global_mut::<AppState>().poll_changes();
            if changed {
                cx.global_mut::<AppState>().reload();
                after_settings_change(cx);
                self.toasts.push(ToastKind::Info, "Configuration reloaded", None);
                cx.notify();
            }
            let appearance = window.appearance();
            if appearance != self.appearance {
                self.appearance = appearance;
                apply_theme(cx);
                cx.refresh_windows();
            }
        }
        if self.ticks.is_multiple_of(40) && cx.global::<AppState>().settings.appearance.show_sidebar {
            self.refresh_sidebar_data(cx);
        }
    }

    fn refresh_sidebar_data(&mut self, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        if let Some(h) = &state.history {
            self.recent = h.list_sessions(40, 0).unwrap_or_default();
        }
        let client = state.local_mux();
        if !client.locally_available() {
            self.mux_cache.clear();
            return;
        }
        let task = cx.background_executor().spawn(async move { client.sessions().unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let sessions = task.await;
            this.update(cx, |this, cx| {
                if this.mux_cache != sessions {
                    this.mux_cache = sessions;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_plugin_action(&mut self, plugin: &str, action: PluginAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            PluginAction::Open { profile } => self.open_profile(profile, window, cx),
            PluginAction::OpenProfile { id } => match cx.global::<AppState>().find_profile(&id) {
                Some(p) => self.open_profile(p, window, cx),
                None => self.toasts.push(ToastKind::Error, format!("{plugin}: unknown profile {id}"), None),
            },
            PluginAction::SendText { text } => {
                if let Some(v) = self.active_view().cloned() {
                    v.update(cx, |v, cx| {
                        v.send_text(&text);
                        cx.notify();
                    });
                }
            }
            PluginAction::Notify { text } => self.toasts.push(ToastKind::Info, text, Some(plugin.to_owned())),
            PluginAction::SetTheme { theme } => update_settings(cx, |s| s.appearance.theme = theme),
            PluginAction::RunCommand { command } => self.run_command(&command, window, cx),
        }
        cx.notify();
    }

    // ----- overlays ----------------------------------------------------------------

    fn set_overlay(&mut self, overlay: Overlay, sub: Option<Subscription>, cx: &mut Context<Self>) {
        self.overlay = Some(overlay);
        self.overlay_sub = sub;
        cx.notify();
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.overlay_sub = None;
        if let Some(id) = self.preview_theme.take() {
            let state = cx.global::<AppState>();
            let theme = ActiveTheme::new(state.themes.resolve(&id).clone(), &state.settings.appearance);
            cx.set_global(theme);
            cx.refresh_windows();
        }
        self.activate(self.active, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_picker(
        &mut self,
        kind: PickerKind,
        title: &str,
        placeholder: &str,
        items: Vec<PickerItem>,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = title.to_owned();
        let picker = cx.new(|cx| {
            let mut p = Picker::new(kind, title, placeholder, items, window, cx);
            if kind == PickerKind::History {
                p = p.with_item_actions();
            }
            if let Some(id) = &select {
                p.select_id(id);
            }
            p
        });
        let sub = cx.subscribe_in(&picker, window, Self::on_picker_event);
        self.set_overlay(Overlay::Picker(picker), Some(sub), cx);
    }

    fn on_picker_event(&mut self, _p: &Entity<Picker>, ev: &PickerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.clone() {
            PickerEvent::Highlighted { kind: PickerKind::Themes, id } => {
                if self.preview_theme.is_none() {
                    self.preview_theme = Some(cx.theme().theme.id.clone());
                }
                let state = cx.global::<AppState>();
                let theme = ActiveTheme::new(state.themes.resolve(&id).clone(), &state.settings.appearance);
                cx.set_global(theme);
                cx.refresh_windows();
            }
            PickerEvent::Highlighted { .. } => {}
            PickerEvent::Dismissed { .. } => self.close_overlay(window, cx),
            PickerEvent::Action { kind: PickerKind::History, id, action } => {
                if let Ok(session) = id.parse() {
                    self.history_action(session, action, HistoryList::Browser, window, cx);
                }
            }
            PickerEvent::Action { .. } => {}
            PickerEvent::Confirmed { kind, id, strong } => {
                self.preview_theme = None;
                self.close_overlay(window, cx);
                match kind {
                    PickerKind::Commands => self.run_command(&id, window, cx),
                    PickerKind::Launch => {
                        if let Some(p) = cx.global::<AppState>().find_profile(&id) {
                            self.open_profile(p, window, cx);
                        }
                    }
                    PickerKind::Themes => update_settings(cx, |s| s.appearance.theme = id),
                    PickerKind::Snippets => {
                        let snippet = cx
                            .global::<AppState>()
                            .plugins
                            .contributions()
                            .snippets
                            .iter()
                            .find(|s| s.name == id)
                            .cloned();
                        if let (Some(s), Some(v)) = (snippet, self.active_view().cloned()) {
                            v.update(cx, |v, cx| {
                                v.send_text(&s.text);
                                cx.notify();
                            });
                        }
                    }
                    PickerKind::NativeMux => self.native_pick(&id, window, cx),
                    PickerKind::Fonts => {}
                    PickerKind::History => {
                        if let Ok(uuid) = id.parse() {
                            self.open_recording(uuid, strong, window, cx);
                        }
                    }
                }
            }
        }
    }

    fn command_items(&self, cx: &App) -> Vec<PickerItem> {
        let keys = keymap(&cx.global::<AppState>().settings.keybindings);
        let mut items: Vec<PickerItem> = COMMANDS
            .iter()
            .map(|c| PickerItem {
                id: c.id.into(),
                icon: Some(IconName::Command),
                title: format!("{}: {}", c.category, c.title),
                subtitle: String::new(),
                kbd: key_for(c.id, &keys),
                keywords: c.id.into(),
                ..Default::default()
            })
            .collect();
        for c in &cx.global::<AppState>().plugins.contributions().commands {
            items.push(PickerItem {
                id: c.id.clone(),
                icon: Some(IconName::Puzzle),
                title: c.label(),
                subtitle: c.plugin.clone().unwrap_or_default(),
                ..Default::default()
            });
        }
        items
    }

    fn profile_items(profiles: Vec<LaunchProfile>) -> Vec<PickerItem> {
        profiles
            .into_iter()
            .map(|p| PickerItem {
                icon: Some(p.kind.into()),
                title: p.name.clone(),
                subtitle: format!(
                    "{} · {}",
                    p.kind.label(),
                    if p.description.is_empty() { p.command.display() } else { p.description.clone() }
                ),
                dimmed: !p.available,
                keywords: p.command.display(),
                id: p.id,
                ..Default::default()
            })
            .collect()
    }

    fn history_items(&self, cx: &App) -> Vec<PickerItem> {
        let Some(h) = &cx.global::<AppState>().history else { return Vec::new() };
        let live = self.open_sessions(cx);
        h.list_sessions(200, 0)
            .unwrap_or_default()
            .into_iter()
            .map(|r| PickerItem {
                badge: Some(if live.contains(&r.id) {
                    ("live".into(), BadgeVariant::Success)
                } else {
                    ("ended".into(), BadgeVariant::Secondary)
                }),
                pinned: r.pinned,
                id: r.id.to_string(),
                icon: Some(r.profile.kind.into()),
                title: r.title.clone(),
                subtitle: format!(
                    "{} · {} · {}",
                    r.profile.name,
                    r.started().format("%b %d %H:%M"),
                    human_bytes(r.bytes)
                ),
                keywords: r.cwd.clone().unwrap_or_default(),
                ..Default::default()
            })
            .collect()
    }

    /// Sessions shown in a tab of any window (live, or a recording being viewed).
    fn open_sessions(&self, cx: &App) -> HashSet<SessionId> {
        let mut out: HashSet<SessionId> = self.tabs.iter().flat_map(Tab::views).map(|v| v.read(cx).session).collect();
        for handle in cx.windows() {
            if let Some(ws) = handle.downcast::<Workspace>()
                && let Ok(other) = ws.read(cx)
                && !std::ptr::eq(other, self)
            {
                out.extend(other.tabs.iter().flat_map(Tab::views).map(|v| v.read(cx).session));
            }
        }
        out
    }

    /// Pin, delete or open-in-new-window from the history browser or search.
    fn history_action(
        &mut self,
        session: SessionId,
        action: ItemAction,
        from: HistoryList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = cx.global::<AppState>().history.clone() else { return };
        match action {
            ItemAction::TogglePin => {
                let pinned = history.session(session).ok().flatten().is_some_and(|r| r.pinned);
                if let Err(err) = history.set_pinned(session, !pinned) {
                    self.toasts.push(ToastKind::Error, "Could not pin session", Some(format!("{err:#}")));
                }
                if let Some(Overlay::Picker(p)) = &self.overlay {
                    let items = self.history_items(cx);
                    p.update(cx, |p, cx| p.set_items(items, cx));
                }
                self.refresh_sidebar_data(cx);
            }
            ItemAction::OpenInNewWindow => {
                self.close_overlay(window, cx);
                cx.global_mut::<AppState>().pending_recording = Some(session);
                crate::open_window(false, cx);
            }
            ItemAction::Delete => {
                if self.open_sessions(cx).contains(&session) {
                    self.toasts.push(
                        ToastKind::Error,
                        "This session is open in a tab",
                        Some("Close its tab first; the recording stays until then.".into()),
                    );
                    return cx.notify();
                }
                let title = history.session(session).ok().flatten().map(|r| r.title).unwrap_or_default();
                self.confirm(
                    format!("Delete the recording of “{title}”?"),
                    "Its output, commands and search index are removed for good. This cannot be undone.",
                    "Delete recording",
                    ConfirmAction::DeleteSession { session, reopen: from },
                    None,
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// Reopens the history list a confirmation came from.
    fn reopen_history(
        &mut self,
        list: HistoryList,
        select: Option<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match list {
            HistoryList::Browser => {
                self.run_command("session.history", window, cx);
                if let (Some(id), Some(Overlay::Picker(p))) = (select, &self.overlay) {
                    p.update(cx, |p, _| p.select_id(&id.to_string()));
                }
            }
            HistoryList::Search(query) => self.open_search(&query, window, cx),
        }
    }

    /// Toast shown when a history feature is used while recording is off.
    fn history_disabled_toast(&mut self, cx: &mut Context<Self>) {
        self.toasts.push_with_action(
            ToastKind::Info,
            "Session history is off",
            Some("Turn recording on to search and restore sessions (applies after a restart).".into()),
            Some(ToastAction::new("Turn on", |_, cx| update_settings(cx, |s| s.history.enabled = true))),
        );
        cx.notify();
    }

    fn open_search(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = cx.global::<AppState>().history.clone() else {
            return self.history_disabled_toast(cx);
        };
        let live = self.open_sessions(cx);
        let search = cx.new(|cx| SessionSearch::new(store, live, query, window, cx));
        let sub = cx.subscribe_in(&search, window, |this, _, ev: &SearchEvent, window, cx| match ev {
            SearchEvent::View(id) => {
                this.close_overlay(window, cx);
                this.open_recording(*id, false, window, cx)
            }
            SearchEvent::Restore(id) => {
                this.close_overlay(window, cx);
                this.open_recording(*id, true, window, cx)
            }
            SearchEvent::Delete { session, query } => {
                this.history_action(*session, ItemAction::Delete, HistoryList::Search(query.clone()), window, cx)
            }
            SearchEvent::OpenInNewWindow(id) => {
                this.history_action(*id, ItemAction::OpenInNewWindow, HistoryList::Search(String::new()), window, cx)
            }
            SearchEvent::Dismissed => this.close_overlay(window, cx),
        });
        self.set_overlay(Overlay::Search(search), Some(sub), cx);
    }

    fn import_theme_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            self.toasts.push(
                ToastKind::Error,
                "Clipboard is empty",
                Some("Copy the CSS from tweakcn.com → Code first.".into()),
            );
            return;
        };
        let id = format!("imported-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let themes = redshell_theme::import_css(&text, &id, "Imported");
        if themes.is_empty() {
            self.toasts.push(
                ToastKind::Error,
                "No theme found in clipboard",
                Some("Expected CSS with --background, --primary, … variables.".into()),
            );
            return;
        }
        let path = cx.global::<AppState>().paths.themes_dir().join(format!("{id}.css"));
        if let Err(err) = std::fs::write(&path, text) {
            self.toasts.push(ToastKind::Error, "Could not save theme", Some(err.to_string()));
            return;
        }
        let dark = themes.iter().find(|t| t.is_dark()).or(themes.first()).map(|t| t.id.clone()).unwrap_or_default();
        cx.global_mut::<AppState>().reload();
        update_settings(cx, |s| s.appearance.theme = dark);
        self.toasts.push(ToastKind::Success, "Theme imported", Some(path.display().to_string()));
    }

    fn editor_profile(path: &std::path::Path) -> LaunchProfile {
        let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| {
            if cfg!(windows) {
                "notepad.exe".into()
            } else if which::which("nano").is_ok() {
                "nano".into()
            } else {
                "vi".into()
            }
        });
        let mut parts = editor.split_whitespace().map(str::to_owned);
        let program = parts.next().unwrap_or_else(|| "vi".into());
        LaunchProfile {
            id: "editor:config".into(),
            name: "config.toml".into(),
            kind: LaunchKind::Shell,
            description: "Editing configuration".into(),
            available: true,
            command: CommandSpec::new(program).args(parts).arg(path.display().to_string()),
        }
    }

    // ----- rendering helpers -------------------------------------------------------

    /// Renders a pane tree. Splits size their children by ratio; each divider
    /// is a 1px line with a wider invisible handle on top that can be dragged
    /// (double-click resets the split to equal sizes).
    fn render_panes(
        &self,
        tab: usize,
        node: &Panes,
        path: &mut Vec<usize>,
        active: EntityId,
        multi: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        // Split separators: theme-derived but visible on any background.
        let divider = alpha(ui.muted_foreground, 0.22);
        match node {
            // The focused pane of a split gets a soft inset ring (inactive
            // panes are dimmed by the view itself); the ring floats inside
            // the terminal padding so it never touches the dividers.
            PaneNode::Leaf(v) => div()
                .relative()
                .flex_1()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(v.clone())
                .when(multi && v.entity_id() == active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset(px(3.))
                            .rounded(t.radius_lg())
                            .border_1()
                            .border_color(alpha(ui.ring, 0.35)),
                    )
                })
                .into_any_element(),
            PaneNode::Split { axis, children, ratios } => {
                let horizontal = *axis == Axis::Horizontal;
                let mut items: Vec<AnyElement> = Vec::with_capacity(children.len() * 2);
                for (i, (child, ratio)) in children.iter().zip(ratios).enumerate() {
                    path.push(i);
                    let inner = self.render_panes(tab, child, path, active, multi, cx);
                    path.pop();
                    items.push(
                        div()
                            .flex()
                            .flex_basis(gpui::relative(*ratio))
                            .flex_grow()
                            .flex_shrink()
                            .min_w_0()
                            .min_h_0()
                            .when(i > 0, |d| {
                                let d = if horizontal { d.border_l_1() } else { d.border_t_1() };
                                d.border_color(divider)
                            })
                            .child(inner)
                            .into_any_element(),
                    );
                }
                for (divider, at) in divider_positions(ratios).into_iter().enumerate() {
                    let drag = DividerDrag { tab, path: path.clone(), divider };
                    let reset_path = path.clone();
                    let id = SharedString::from(format!("divider-{tab}-{path:?}-{divider}"));
                    let handle = div().id(id).absolute().occlude().hover(|s| s.bg(alpha(ui.ring, 0.35)));
                    let handle = if horizontal {
                        handle.top_0().bottom_0().left(gpui::relative(at)).ml(px(-3.)).w(px(7.)).cursor_col_resize()
                    } else {
                        handle.left_0().right_0().top(gpui::relative(at)).mt(px(-3.)).h(px(7.)).cursor_row_resize()
                    };
                    items.push(
                        handle
                            .on_drag(drag, |_, _, _, cx| cx.new(|_| DragGhost))
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                if ev.click_count() >= 2
                                    && let Some(i) = this.tab_index(tab)
                                    && this.tabs[i].root.equalize(&reset_path)
                                {
                                    cx.notify();
                                }
                            }))
                            .into_any_element(),
                    );
                }
                let own_path = path.clone();
                let row = div().relative().flex().size_full().min_w_0().min_h_0().on_drag_move(cx.listener(
                    move |this, ev: &gpui::DragMoveEvent<DividerDrag>, _, cx| {
                        let drag = ev.drag(cx);
                        if drag.tab != tab || drag.path != own_path {
                            return;
                        }
                        let divider = drag.divider;
                        let b = ev.bounds;
                        let at = if horizontal {
                            (ev.event.position.x - b.origin.x) / b.size.width.max(px(1.))
                        } else {
                            (ev.event.position.y - b.origin.y) / b.size.height.max(px(1.))
                        };
                        if let Some(i) = this.tab_index(tab)
                            && this.tabs[i].root.move_divider(&own_path, divider, at)
                        {
                            cx.notify();
                        }
                    },
                ));
                let row = if horizontal { row.flex_row() } else { row.flex_col() };
                row.children(items).into_any_element()
            }
        }
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let titles: Vec<String> = self.tabs.iter().map(|tab| tab.active.read(cx).title()).collect();
        let tabs = self.tabs.iter().enumerate().map(|(i, tab)| {
            let active = i == self.active;
            let view = tab.active.read(cx);
            let title = view.title();
            // Tabs with the same title get their position (the Alt+N
            // shortcut) as a quiet suffix so they can be told apart.
            let duplicate = titles.iter().filter(|t| **t == title).count() > 1;
            let kind = view.kind();
            let activity = tab.views().iter().any(|v| v.read(cx).has_activity);
            let exited = view.exited.is_some() && !view.read_only;
            let panes = tab.views().len();
            let tab_id = tab.id;
            let tip_meta = [view.cwd.clone(), Some(view.profile.name.clone())]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty() && *s != title)
                .collect::<Vec<_>>()
                .join(" · ");
            let tooltip = Tooltip::with_meta(title.clone(), Some(tip_meta));
            let dragged = DraggedTab { id: tab_id, icon: kind.into(), title: title.clone().into() };
            div()
                .id(("tab", tab.id))
                .group("tab")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(30.))
                .max_w(px(240.))
                .pl(px(10.))
                .pr(px(6.))
                .rounded(t.radius_md())
                .cursor_pointer()
                .text_size(t.text_sm())
                .when(active, |d| d.bg(ui.background).shadow_sm().border_1().border_color(ui.border))
                .when(!active, |d| {
                    d.border_1()
                        .border_color(alpha(ui.border, 0.5))
                        .bg(alpha(ui.muted, 0.35))
                        .text_color(ui.muted_foreground)
                        .hover(|s| s.bg(alpha(ui.accent, 0.6)).text_color(ui.foreground))
                })
                .tooltip(tooltip)
                .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(alpha(ui.primary, 0.12)).border_color(ui.ring))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    this.move_tab(dragged.id, tab_id, window, cx)
                }))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    this.activate_tab_id(tab_id, window, cx);
                    if ev.click_count() >= 2 {
                        this.run_command("tab.rename", window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        // Keep the root from taking focus away from the
                        // confirmation that is about to open.
                        window.prevent_default();
                        if let Some(i) = this.tab_index(tab_id) {
                            this.request_close_tab(i, window, cx)
                        }
                    }),
                )
                .child(Icon::new(kind.into()).color(if active { ui.primary } else { ui.muted_foreground }))
                .child(div().flex_1().min_w_0().whitespace_nowrap().text_ellipsis().child(SharedString::from(title)))
                .when(duplicate, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(t.text_xs())
                            .text_color(ui.muted_foreground)
                            .child(SharedString::from(format!("{}", i + 1))),
                    )
                })
                .when(active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(-1.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(ui.primary),
                    )
                })
                .when(panes > 1, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(3.))
                            .text_size(t.text_xs())
                            .text_color(ui.muted_foreground)
                            .child(Icon::new(IconName::LayoutGrid).size(IconSize::XSmall))
                            .child(SharedString::from(format!("{panes}"))),
                    )
                })
                .when(activity && !active, |d| d.child(div().size(px(6.)).rounded_full().bg(ui.primary)))
                .when(exited, |d| d.child(div().size(px(6.)).rounded_full().bg(ui.muted_foreground)))
                .child(
                    div()
                        .id(("close", tab.id))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(t.radius_sm())
                        .text_color(ui.muted_foreground)
                        .invisible()
                        .when(active, |d| d.visible())
                        .group_hover("tab", |s| s.visible())
                        .hover(|s| s.bg(ui.accent).text_color(ui.foreground))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if let Some(i) = this.tab_index(tab_id) {
                                this.request_close_tab(i, window, cx)
                            }
                        }))
                        .child(Icon::new(IconName::Close).size(IconSize::XSmall)),
                )
        });
        div()
            .id("tab-bar")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(40.))
            .px(px(8.))
            .bg(ui.sidebar)
            .border_b_1()
            .border_color(ui.border)
            .overflow_x_scroll()
            .children(tabs)
            .child(
                Button::new("new-tab")
                    .icon(IconName::Plus)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("tab.new", w, cx))),
            )
            .child(
                Button::new("launch")
                    .icon(IconName::ChevronDown)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("palette.launch", w, cx))),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let state = cx.global::<AppState>();
        let width = px(state.settings.appearance.sidebar_width);
        let recording = state.history.is_some();

        let open_tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let tab_id = tab.id;
                let v = tab.active.read(cx);
                let sub = v.cwd.clone().unwrap_or_else(|| v.profile.description.clone());
                ListItem::new(("side-tab", tab.id), v.title())
                    .icon(v.kind().into())
                    .subtitle(sub)
                    .dense(true)
                    .selected(i == self.active)
                    .when(i != self.active && tab.views().iter().any(|v| v.read(cx).has_activity), |l| {
                        l.end(div().size(px(6.)).rounded_full().bg(ui.primary))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.activate_tab_id(tab_id, w, cx)))
            })
            .collect::<Vec<_>>();

        let launch_row = |p: LaunchProfile, cx: &mut Context<Self>| {
            let id = SharedString::from(format!("side-{}", p.id));
            let available = p.available;
            ListItem::new(id, p.name.clone())
                .icon(p.kind.into())
                .subtitle(p.description.clone())
                .dense(true)
                .dimmed(!available)
                .on_click(cx.listener(move |this, _, w, cx| this.open_profile(p.clone(), w, cx)))
        };

        let shells: Vec<LaunchProfile> = state
            .all_profiles()
            .into_iter()
            .filter(|p| matches!(p.kind, LaunchKind::Shell | LaunchKind::Plugin))
            .collect();
        let (agents, missing_agents): (Vec<_>, Vec<_>) =
            state.profiles_of(LaunchKind::Agent).into_iter().partition(|p| p.available);
        let missing_agents = missing_agents.len();
        let history_on = state.settings.history.enabled;
        let hosts = state.profiles_of(LaunchKind::Ssh);
        let mux_program = state.local_mux().mux.program();
        let mux_sessions = self.mux_cache.clone();
        let recent = self.recent.clone();

        let shell_rows: Vec<_> = shells.into_iter().map(|p| launch_row(p, cx)).collect();
        let agent_rows: Vec<_> = agents.into_iter().map(|p| launch_row(p, cx)).collect();
        let has_agents = !agent_rows.is_empty();
        let host_rows: Vec<_> = hosts.into_iter().map(|p| launch_row(p, cx)).collect();
        let mux_rows: Vec<_> = mux_sessions
            .into_iter()
            .map(|s| {
                let name = s.name.clone();
                ListItem::new(SharedString::from(format!("mux-{}", s.name)), s.name.clone())
                    .icon(IconName::LayoutGrid)
                    .subtitle(format!(
                        "{} window{}{}",
                        s.windows,
                        if s.windows == 1 { "" } else { "s" },
                        if s.attached { " · attached" } else { "" }
                    ))
                    .dense(true)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let p = cx.global::<AppState>().local_mux().attach_profile(&name);
                        this.open_profile(p, w, cx);
                    }))
            })
            .collect();
        let open_now = self.open_sessions(cx);
        let recent_rows: Vec<_> = recent_entries(recent, &open_now)
            .into_iter()
            .map(|r| {
                let id = r.id;
                ListItem::new(SharedString::from(format!("recent-{}", r.id)), r.title.clone())
                    .icon(IconName::History)
                    .subtitle(format!("{} · {}", r.profile.name, r.started().format("%b %d %H:%M")))
                    .dense(true)
                    .on_click(cx.listener(move |this, _, w, cx| this.open_recording(id, false, w, cx)))
            })
            .collect();

        let header_button = |id: &'static str, icon: IconName, cmd: &'static str, cx: &mut Context<Self>| {
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(move |this, _, w, cx| this.run_command(cmd, w, cx)))
        };
        let section = |label: &str, action: Option<AnyElement>, cx: &App| {
            let t = cx.theme();
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(24.))
                .mt(px(10.))
                .mb(px(2.))
                .pl(px(10.))
                .pr(px(4.))
                .text_size(t.text_xs())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ui().muted_foreground)
                .child(label.to_uppercase())
                .children(action)
        };

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(width)
            .h_full()
            .bg(ui.sidebar)
            .text_color(ui.sidebar_foreground)
            .border_r_1()
            .border_color(ui.sidebar_border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(40.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(ui.sidebar_border)
                    .child(div().size(px(10.)).rounded_full().bg(ui.primary).shadow_sm())
                    .child(div().flex_1().font_weight(FontWeight::BOLD).text_size(t.ui_size + px(1.)).child("RedShell"))
                    .when(recording, |d| d.child(Badge::new("● rec").variant(BadgeVariant::Primary)))
                    .child(header_button("side-search", IconName::Search, "session.search", cx))
                    .child(header_button("side-settings", IconName::Settings, "settings.open", cx)),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(6.))
                    .pb(px(12.))
                    .child(section("Open sessions", None, cx))
                    .children(open_tabs)
                    .child(section("Shells", None, cx))
                    .children(shell_rows)
                    .child(section(
                        "AI agents",
                        Some(header_button("side-agent", IconName::Plus, "agent.launch", cx).into_any_element()),
                        cx,
                    ))
                    .when(agent_rows.is_empty(), |d| {
                        d.child(sidebar_hint(
                            "No AI coding agents found on PATH.",
                            Some(hint_button("hint-agents", "See install commands", "agent.launch", cx)),
                            cx,
                        ))
                    })
                    .children(agent_rows)
                    .when(has_agents && missing_agents > 0, |d| {
                        d.child(sidebar_hint(
                            "",
                            Some(hint_button(
                                "hint-more-agents",
                                &format!("{missing_agents} more you can install…"),
                                "agent.launch",
                                cx,
                            )),
                            cx,
                        ))
                    })
                    .child(section(
                        "SSH hosts",
                        Some(header_button("side-ssh", IconName::Plus, "ssh.connect", cx).into_any_element()),
                        cx,
                    ))
                    .children(host_rows)
                    .when(host_rows_empty(cx), |d| {
                        d.child(sidebar_hint(
                            "Hosts come from ~/.ssh/config and [[ssh.hosts]] in config.toml.",
                            Some(hint_button("hint-ssh", "Add a host in config.toml", "settings.edit_file", cx)),
                            cx,
                        ))
                    })
                    .child(section(
                        mux_program,
                        Some(header_button("side-mux", IconName::Ellipsis, "mux.manage", cx).into_any_element()),
                        cx,
                    ))
                    .children(mux_rows)
                    .child(section(
                        "Recent",
                        Some(header_button("side-hist", IconName::Ellipsis, "session.history", cx).into_any_element()),
                        cx,
                    ))
                    .when(!history_on, |d| {
                        d.child(sidebar_hint(
                            "Recording is off: sessions are not saved or searchable.",
                            Some(
                                Button::new("hint-history")
                                    .label("Turn on recording")
                                    .size(ButtonSize::Xs)
                                    .variant(ButtonVariant::Outline)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        update_settings(cx, |s| s.history.enabled = true);
                                        this.toasts.push(
                                            ToastKind::Success,
                                            "Recording turned on",
                                            Some("New sessions are recorded after RedShell restarts.".into()),
                                        );
                                        cx.notify();
                                    })),
                            ),
                            cx,
                        ))
                    })
                    .when(history_on && recent_rows.is_empty(), |d| {
                        d.child(sidebar_hint("Closed sessions are listed here, ready to view or restore.", None, cx))
                    })
                    .children(recent_rows),
            )
    }

    fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let keys = keymap(&cx.global::<AppState>().settings.keybindings);
        let palette_key = key_for("palette.commands", &keys).unwrap_or_default();
        let search_key = key_for("session.search", &keys).unwrap_or_default();
        let (kind, left, size) = match self.active_view() {
            Some(v) => {
                let v = v.read(cx);
                let mut left = v.profile.name.clone();
                if let Some(cwd) = &v.cwd {
                    left.push_str(&format!("  ·  {cwd}"));
                }
                let size = v.grid_size().map(|s| format!("{} × {}", s.cols, s.rows)).unwrap_or_default();
                (Some(v.kind()), left, size)
            }
            None => (None, String::new(), String::new()),
        };
        // "Pane 2 of 3" when the tab is split.
        let pane = self.tabs.get(self.active).and_then(|tab| {
            let views = tab.views();
            let at = views.iter().position(|v| *v == tab.active)?;
            (views.len() > 1).then(|| format!("Pane {} of {}", at + 1, views.len()))
        });
        let theme_name = t.theme.name.clone();
        let _ = window;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .h(px(24.))
            .px(px(12.))
            .bg(ui.sidebar)
            .border_t_1()
            .border_color(ui.border)
            .text_size(t.text_xs())
            .text_color(ui.muted_foreground)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .children(kind.map(|k| Icon::new(k.into()).size(IconSize::XSmall)))
                    .child(div().min_w_0().whitespace_nowrap().text_ellipsis().child(SharedString::from(left))),
            )
            .children(pane.map(SharedString::from))
            .when(!size.is_empty(), |d| {
                d.child(
                    div()
                        .id("status-size")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .tooltip(Tooltip::text("Terminal size in columns × rows"))
                        .child(Icon::new(IconName::Rows).size(IconSize::XSmall))
                        .child(SharedString::from(size)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(Icon::new(IconName::Palette).size(IconSize::XSmall))
                    .child(SharedString::from(theme_name)),
            )
            .child(div().flex().gap(px(4.)).items_center().child(Kbd::new(search_key)).child("search"))
            .child(div().flex().gap(px(4.)).items_center().child(Kbd::new(palette_key)).child("commands"))
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let state = cx.global::<AppState>();
        let plugins: Vec<_> = state.plugins.plugins().cloned().collect();
        let dir = state.paths.plugins_dir().display().to_string();
        let this = cx.entity().downgrade();
        Modal::new("plugins")
            .width(px(560.))
            .on_backdrop_click(move |w, cx| {
                this.update(cx, |this, cx| this.close_overlay(w, cx)).ok();
            })
            .child(modal_header("Plugins", Some(format!("Drop plugin folders into {dir}").into()), cx))
            .child(div().p(px(12.)).flex().flex_col().gap(px(4.)).children(plugins.into_iter().map(|p| {
                ListItem::new(SharedString::from(format!("plugin-{}", p.id)), format!("{} {}", p.name, p.version))
                    .icon(IconName::Puzzle)
                    .subtitle(if p.description.is_empty() { p.id.clone() } else { p.description.clone() })
            })))
            .child(div().px(px(24.)).pb(px(16.)).text_size(t.text_xs()).text_color(ui.muted_foreground).child("Plugins contribute commands, launch profiles, themes and snippets via plugin.toml, and may run a hook process (any language) that receives events as JSON lines."))
            .into_any_element()
    }
}

/// The sidebar's Recent list: sessions not open in a tab, newest first, with
/// repeats of the same title and folder collapsed into the newest one.
fn recent_entries(records: Vec<SessionRecord>, open: &HashSet<SessionId>) -> Vec<SessionRecord> {
    let mut seen = HashSet::new();
    records
        .into_iter()
        .filter(|r| !open.contains(&r.id))
        .filter(|r| seen.insert((r.title.clone(), r.cwd.clone(), r.profile.id.clone())))
        .take(6)
        .collect()
}

/// Muted explanatory text with an optional action, for empty sidebar sections.
fn sidebar_hint(text: &str, action: Option<Button>, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.))
        .px(px(10.))
        .py(px(4.))
        .text_size(t.text_xs())
        .text_color(t.ui().muted_foreground)
        .when(!text.is_empty(), |d| d.child(SharedString::from(text.to_owned())))
        .children(action)
        .into_any_element()
}

/// Small outline button running a command, for sidebar hints.
fn hint_button(id: &'static str, label: &str, command: &'static str, cx: &mut Context<Workspace>) -> Button {
    Button::new(id)
        .label(label.to_owned())
        .size(ButtonSize::Xs)
        .variant(ButtonVariant::Outline)
        .on_click(cx.listener(move |this, _, w, cx| this.run_command(command, w, cx)))
}

/// The install command from an unavailable agent's description
/// ("Not installed — npm install -g …"), when it is a runnable command.
fn install_command(description: &str) -> Option<String> {
    let hint = description.strip_prefix("Not installed — ")?.trim();
    (!hint.is_empty() && !hint.starts_with("see ")).then(|| hint.to_owned())
}

fn host_rows_empty(cx: &App) -> bool {
    cx.global::<AppState>().ssh.hosts().is_empty()
}

/// Recorded output (tail) + mode reset + a dim separator.
fn restore_prelude(history: &redshell_history::HistoryStore, record: &SessionRecord) -> Vec<u8> {
    let mut bytes = history.load_output(record.id).unwrap_or_default();
    if bytes.len() > MAX_PRELUDE {
        bytes.drain(..bytes.len() - MAX_PRELUDE);
    }
    bytes.extend_from_slice(b"\x1b[?1049l\x1b[?25h\x1b[0m\r\n");
    let stamp = record.started().format("%b %d %H:%M");
    bytes.extend_from_slice(restore_rule(&format!("restored session from {stamp}"), record.cols as usize).as_bytes());
    bytes
}

/// A dim full-width rule with a centred label (`──── label ────`), sized to
/// the recorded grid width (bounded, so it never wraps in a typical pane).
fn restore_rule(label: &str, cols: usize) -> String {
    let width = cols.clamp(40, 120);
    let label = format!(" {label} ");
    let side = width.saturating_sub(label.chars().count()) / 2;
    let left = "─".repeat(side.max(2));
    let right = "─".repeat(width.saturating_sub(side + label.chars().count()).max(2));
    format!("\r\n\x1b[2m{left}\x1b[22;3m{label}\x1b[23;2m{right}\x1b[0m\r\n\r\n")
}

impl CommandTarget for Workspace {
    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Plugin commands are namespaced `<plugin>.<command>`.
        if !COMMANDS.iter().any(|c| c.id == id) {
            if !cx.global_mut::<AppState>().plugins.run_command(id) {
                self.toasts.push(ToastKind::Error, format!("Unknown command {id}"), None);
            }
            cx.notify();
            return;
        }
        self.follow_focus(window, cx);
        let active_view = self.active_view().cloned();
        match id {
            "tab.new" => {
                let cwd = active_view.as_ref().and_then(|v| v.read(cx).current_dir());
                let profile = cx.global::<AppState>().new_local_profile(cwd);
                self.open(LaunchRequest::new(profile), window, cx);
            }
            "tab.close" => self.request_close_tab(self.active, window, cx),
            "tab.duplicate" => {
                if let Some(v) = active_view {
                    let mut p = v.read(cx).profile.clone();
                    if p.kind == LaunchKind::Shell {
                        p.command.cwd = v.read(cx).current_dir();
                    }
                    self.open(LaunchRequest::new(p), window, cx);
                }
            }
            "tab.rename" => {
                let Some(tab) = self.tabs.get(self.active) else { return };
                let tab_id = tab.id;
                let current = tab.active.read(cx).title();
                let input = cx.new(|cx| {
                    let mut i = TextInput::new(cx).placeholder("Tab title (empty = automatic)");
                    i.set_value(current, cx);
                    i
                });
                input.read(cx).focus(window);
                let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Submit => {
                        let title = input.read(cx).value().trim().to_owned();
                        if let Some(Overlay::Rename(_, tab_id)) = &this.overlay {
                            let tab_id = *tab_id;
                            if let Some(tab) = this.tabs.iter().find(|t| t.id == tab_id) {
                                let view = tab.active.clone();
                                let session = view.read(cx).session;
                                view.update(cx, |v, _| v.custom_title = (!title.is_empty()).then(|| title.clone()));
                                if let Some(h) = &cx.global::<AppState>().history
                                    && !title.is_empty()
                                {
                                    let _ = h.rename(session, &title);
                                }
                            }
                        }
                        this.close_overlay(window, cx);
                    }
                    InputEvent::Cancel => this.close_overlay(window, cx),
                    _ => {}
                });
                self.set_overlay(Overlay::Rename(input, tab_id), Some(sub), cx);
            }
            "tab.next" => self.activate((self.active + 1) % self.tabs.len().max(1), window, cx),
            "tab.prev" => {
                self.activate((self.active + self.tabs.len().max(1) - 1) % self.tabs.len().max(1), window, cx)
            }
            "tab.move_left" if self.active > 0 => {
                self.tabs.swap(self.active, self.active - 1);
                self.active -= 1;
                self.persist(window, cx);
                cx.notify();
            }
            "tab.move_right" if self.active + 1 < self.tabs.len() => {
                self.tabs.swap(self.active, self.active + 1);
                self.active += 1;
                self.persist(window, cx);
                cx.notify();
            }
            "tab.move_left" | "tab.move_right" => {}
            id if id.starts_with("tab.activate_") => {
                let n: usize = id.trim_start_matches("tab.activate_").parse().unwrap_or(1);
                let index = if n == 9 { self.tabs.len().saturating_sub(1) } else { n - 1 };
                if index < self.tabs.len() {
                    self.activate(index, window, cx);
                }
            }
            "pane.split_right" => self.split(Axis::Horizontal, window, cx),
            "pane.split_down" => self.split(Axis::Vertical, window, cx),
            "pane.focus_next" => self.focus_pane(1, window, cx),
            "pane.focus_prev" => self.focus_pane(-1, window, cx),
            "pane.close" => self.request_close_pane(window, cx),
            "palette.commands" => {
                let items = self.command_items(cx);
                self.open_picker(PickerKind::Commands, "Commands", "Type a command…", items, None, window, cx);
            }
            "palette.launch" => {
                let items = Self::profile_items(cx.global::<AppState>().all_profiles());
                self.open_picker(
                    PickerKind::Launch,
                    "Open",
                    "Shells, agents, SSH hosts, plugin profiles…",
                    items,
                    None,
                    window,
                    cx,
                );
            }
            "agent.launch" => {
                let items = Self::profile_items(cx.global::<AppState>().profiles_of(LaunchKind::Agent));
                self.open_picker(
                    PickerKind::Launch,
                    "AI agents",
                    "Claude Code, Codex, Gemini…",
                    items,
                    None,
                    window,
                    cx,
                );
            }
            "ssh.connect" => {
                let items = Self::profile_items(cx.global::<AppState>().profiles_of(LaunchKind::Ssh));
                self.open_picker(PickerKind::Launch, "SSH hosts", "Connect to…", items, None, window, cx);
            }
            "theme.select" => {
                let items = cx
                    .global::<AppState>()
                    .themes
                    .iter()
                    .map(|th| PickerItem {
                        id: th.id.clone(),
                        icon: Some(if th.is_dark() { IconName::Moon } else { IconName::Sun }),
                        title: th.name.clone(),
                        subtitle: format!("{} · {}", if th.is_dark() { "dark" } else { "light" }, th.source),
                        ..Default::default()
                    })
                    .collect();
                let current = cx.theme().theme.id.clone();
                self.open_picker(
                    PickerKind::Themes,
                    "Themes (live preview)",
                    "Search themes…",
                    items,
                    Some(current),
                    window,
                    cx,
                );
            }
            "theme.import_clipboard" => self.import_theme_from_clipboard(cx),
            "snippet.insert" => {
                let items = cx
                    .global::<AppState>()
                    .plugins
                    .contributions()
                    .snippets
                    .iter()
                    .map(|s| PickerItem {
                        id: s.name.clone(),
                        icon: Some(IconName::Scissors),
                        title: s.name.clone(),
                        subtitle: s.text.clone(),
                        ..Default::default()
                    })
                    .collect();
                self.open_picker(
                    PickerKind::Snippets,
                    "Snippets",
                    "Insert into the terminal…",
                    items,
                    None,
                    window,
                    cx,
                );
            }
            "session.search" => self.open_search("", window, cx),
            "session.history" if cx.global::<AppState>().history.is_none() => self.history_disabled_toast(cx),
            "session.history" => {
                let items = self.history_items(cx);
                self.open_picker(PickerKind::History, "Session history", "Filter sessions…", items, None, window, cx);
            }
            "session.export" => {
                let state = cx.global::<AppState>();
                if let (Some(h), Some(v)) = (state.history.clone(), active_view) {
                    let (id, title) = (v.read(cx).session, v.read(cx).title());
                    let safe: String =
                        title.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
                    let path = state
                        .paths
                        .exports_dir()
                        .join(format!("{safe}-{}.cast", chrono::Local::now().format("%Y%m%d-%H%M%S")));
                    h.flush();
                    match h.export_asciicast(id, &path) {
                        Ok(()) => {
                            self.toasts.push(ToastKind::Success, "Session exported", Some(path.display().to_string()))
                        }
                        Err(err) => self.toasts.push(ToastKind::Error, "Export failed", Some(format!("{err:#}"))),
                    }
                }
            }
            "session.restart" => self.restart_active(window, cx),
            "terminal.clear" => {
                if let Some(t) = active_view.as_ref().and_then(|v| v.read(cx).terminal().cloned()) {
                    t.clear_scrollback();
                }
            }
            "terminal.copy" => {
                if let Some(text) = active_view.and_then(|v| v.read(cx).terminal().and_then(|t| t.selection_text())) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            "terminal.paste" => {
                let Some(v) = active_view else { return };
                let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
                let guard = cx.global::<AppState>().settings.safety.confirm_multiline_paste;
                if guard && text.trim_end().contains('\n') && !v.read(cx).bracketed_paste() {
                    let lines = text.trim_end().lines().count();
                    let preview: String = text.lines().take(6).collect::<Vec<_>>().join("\n");
                    self.confirm(
                        format!("Paste {lines} lines?"),
                        preview,
                        "Paste",
                        ConfirmAction::Paste(text),
                        None,
                        window,
                        cx,
                    );
                } else {
                    v.update(cx, |v, cx| {
                        v.paste(&text);
                        cx.notify();
                    });
                }
            }
            id if TerminalView::handles_command(id) => {
                if let Some(v) = active_view {
                    v.update(cx, |v, cx| v.run_command(id, window, cx));
                }
            }
            "terminal.select_all" => {
                if let Some(t) = active_view.as_ref().and_then(|v| v.read(cx).terminal().cloned()) {
                    t.select_all();
                }
            }
            "terminal.page_up" | "terminal.page_down" | "terminal.scroll_top" | "terminal.scroll_bottom" => {
                if let Some(t) = active_view.as_ref().and_then(|v| v.read(cx).terminal().cloned()) {
                    match id {
                        "terminal.page_up" => t.scroll_page(true),
                        "terminal.page_down" => t.scroll_page(false),
                        "terminal.scroll_top" => t.scroll_to(true),
                        _ => t.scroll_to(false),
                    }
                }
            }
            "view.zoom_in" => update_settings(cx, |s| s.appearance.font_size += 1.0),
            "view.zoom_out" => update_settings(cx, |s| s.appearance.font_size -= 1.0),
            "view.zoom_reset" => update_settings(cx, |s| {
                s.appearance.font_size = redshell_core::settings::AppearanceSettings::default().font_size
            }),
            "view.toggle_sidebar" => update_settings(cx, |s| s.appearance.show_sidebar = !s.appearance.show_sidebar),
            "view.toggle_fullscreen" => window.toggle_fullscreen(),
            "settings.open" => {
                let view = cx.new(|cx| SettingsView::new(window, cx));
                let sub = cx.subscribe_in(&view, window, |this, _, ev: &SettingsEvent, window, cx| match ev {
                    SettingsEvent::Close => this.close_overlay(window, cx),
                    SettingsEvent::EditFile => {
                        this.close_overlay(window, cx);
                        this.run_command("settings.edit_file", window, cx);
                    }
                    SettingsEvent::ImportTheme => this.import_theme_from_clipboard(cx),
                    SettingsEvent::RevealConfig => this.run_command("settings.reveal", window, cx),
                });
                self.set_overlay(Overlay::Settings(view), Some(sub), cx);
            }
            "settings.edit_file" => {
                let path = cx.global::<AppState>().paths.settings_file();
                self.open(LaunchRequest::new(Self::editor_profile(&path)), window, cx);
            }
            "settings.reload" => {
                cx.global_mut::<AppState>().reload();
                after_settings_change(cx);
                self.toasts.push(ToastKind::Info, "Configuration reloaded", None);
            }
            "settings.reveal" => {
                let dir = cx.global::<AppState>().paths.config_dir.clone();
                cx.reveal_path(&dir);
            }
            "mux.manage" => {
                let view = cx.new(|cx| MuxManager::new(window, cx));
                let sub = cx.subscribe_in(&view, window, |this, _, ev: &MuxEvent, window, cx| match ev {
                    MuxEvent::Attach(profile) => {
                        this.close_overlay(window, cx);
                        this.open_profile(profile.clone(), window, cx);
                    }
                    MuxEvent::RequestKill { target, session } => {
                        this.close_overlay(window, cx);
                        this.confirm(
                            format!("Kill session “{session}”?"),
                            "Every program running inside it is terminated. This cannot be undone.",
                            "Kill session",
                            ConfirmAction::KillMux { target: target.clone(), session: session.clone() },
                            None,
                            window,
                            cx,
                        );
                    }
                    MuxEvent::AttachNative { target, session } => {
                        this.close_overlay(window, cx);
                        this.attach_native(target, session, window, cx);
                    }
                    MuxEvent::Close => this.close_overlay(window, cx),
                });
                self.set_overlay(Overlay::Mux(view), Some(sub), cx);
            }
            "mux.attach_native" => self.open_native_picker(window, cx),
            "plugins.list" => self.set_overlay(Overlay::Plugins, None, cx),
            "app.new_window" => crate::open_window(false, cx),
            "app.quit" => self.request_quit(window, cx),
            other => log::warn!("unhandled command {other}"),
        }
        cx.notify();
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let a = cx.global::<AppState>().settings.appearance.clone();

        if let Some(tab) = self.tabs.get(self.active) {
            let title = format!("{} — RedShell", Self::tab_title(tab, cx));
            window.set_window_title(&title);
        }

        let panes: AnyElement = match self.tabs.get(self.active) {
            Some(tab) => {
                let multi = tab.views().len() > 1;
                self.render_panes(tab.id, &tab.root, &mut Vec::new(), tab.active.entity_id(), multi, cx)
            }
            None => div().into_any_element(),
        };

        let background = a.background_image.clone().map(|path| {
            let path = if let Some(rest) = path.to_str().and_then(|p| p.strip_prefix("~/")) {
                std::env::var("HOME").map(|h| std::path::PathBuf::from(h).join(rest)).unwrap_or(path)
            } else {
                path
            };
            let fit = match a.background_image_fit {
                redshell_core::settings::ImageFit::Cover => ObjectFit::Cover,
                redshell_core::settings::ImageFit::Contain => ObjectFit::Contain,
                redshell_core::settings::ImageFit::Fill => ObjectFit::Fill,
                redshell_core::settings::ImageFit::None => ObjectFit::None,
            };
            div().absolute().inset_0().opacity(a.background_image_opacity).child(img(path).size_full().object_fit(fit))
        });

        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(a.tab_bar == TabBarPosition::Top, |d| d.child(self.render_tab_bar(cx)))
            .child(div().relative().flex().flex_1().min_h_0().children(background).child(panes))
            .when(a.tab_bar == TabBarPosition::Bottom, |d| d.child(self.render_tab_bar(cx)));

        let overlay: Option<AnyElement> = match &self.overlay {
            Some(Overlay::Picker(p)) => Some(p.clone().into_any_element()),
            Some(Overlay::Search(s)) => Some(s.clone().into_any_element()),
            Some(Overlay::Confirm(c)) => Some(c.clone().into_any_element()),
            Some(Overlay::Settings(s)) => Some(s.clone().into_any_element()),
            Some(Overlay::Mux(m)) => Some(m.clone().into_any_element()),
            Some(Overlay::Plugins) => Some(self.render_plugins(cx)),
            Some(Overlay::Rename(input, _)) => {
                let this = cx.entity().downgrade();
                Some(
                    Modal::new("rename")
                        .top()
                        .width(px(420.))
                        .on_backdrop_click(move |w, cx| {
                            this.update(cx, |this, cx| this.close_overlay(w, cx)).ok();
                        })
                        .child(modal_header("Rename tab", None, cx))
                        .child(div().px(px(24.)).pb(px(20.)).pt(px(4.)).child(input.clone()))
                        .into_any_element(),
                )
            }
            None => None,
        };

        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_root_mouse_up))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(ui.background.with_alpha(if a.window_background == redshell_core::settings::WindowBackground::Opaque {
                1.0
            } else {
                a.background_opacity
            }))
            .text_color(ui.foreground)
            .font_family(t.ui_font.clone())
            .text_size(t.ui_size)
            .child(
                div().flex().flex_1().min_h_0().when(a.show_sidebar, |d| d.child(self.render_sidebar(cx))).child(main),
            )
            .when(a.show_status_bar, |d| d.child(self.render_status_bar(window, cx)))
            .children(overlay)
            .when(!self.toasts.is_empty(), |d| d.child(self.toasts.render(cx)));
        register_actions(root, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{move_item, restore_rule};

    #[test]
    fn install_command_is_extracted_from_descriptions() {
        use super::install_command;
        assert_eq!(
            install_command("Not installed — npm install -g @openai/codex").as_deref(),
            Some("npm install -g @openai/codex")
        );
        assert_eq!(install_command("Not installed — see block.github.io/goose"), None);
        assert_eq!(install_command("Anthropic's agentic coding tool"), None);
    }

    #[test]
    fn restore_rule_fills_the_width() {
        let rule = restore_rule("restored", 60);
        // Drop SGR sequences (ESC [ … m) to measure what is visible.
        let mut visible = String::new();
        let mut in_escape = false;
        for c in rule.chars() {
            match c {
                '\x1b' => in_escape = true,
                'm' if in_escape => in_escape = false,
                _ if !in_escape => visible.push(c),
                _ => {}
            }
        }
        assert_eq!(visible.trim().chars().count(), 60);
        assert!(rule.contains(" restored "));
        // Narrow or unknown grids still get a readable rule.
        assert!(restore_rule("restored", 0).matches('─').count() >= 30);
    }

    #[test]
    fn move_item_drops_onto_target_position() {
        let mut v = vec![1, 2, 3, 4];
        move_item(&mut v, 0, 2);
        assert_eq!(v, [2, 3, 1, 4]);
        move_item(&mut v, 3, 0);
        assert_eq!(v, [4, 2, 3, 1]);
        move_item(&mut v, 1, 1);
        assert_eq!(v, [4, 2, 3, 1]);
        move_item(&mut v, 9, 0);
        assert_eq!(v, [4, 2, 3, 1], "out of range is ignored");
    }
}
