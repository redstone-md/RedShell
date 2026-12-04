//! The window's root view: tabs, split panes, sidebar, status bar and every
//! overlay (palette, search, settings, multiplexer manager, confirmations).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EntityId, FocusHandle, Focusable, MouseButton, ObjectFit,
    SharedString, Subscription, Task, Window, WindowAppearance, div, img, px,
};
use redshell_app::askpass::{AskpassRequest, RequestId};
use redshell_app::prompt_queue::PromptQueue;
use redshell_core::display_path::PathDisplay;
use redshell_core::settings::{AppearanceSettings, ConfirmPolicy, SidebarSection, TabBarPosition, WindowsMuxBackend};
use redshell_core::{AppEvent, CommandSpec, LaunchKind, LaunchProfile, SessionId};
use redshell_history::{HistoryStore, SavedTab, SessionRecord};
use redshell_plugin::PluginAction;
use redshell_ui::{
    ActiveTheme, BadgeVariant, Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, Menu, Modal,
    TextInput, ThemeExt, ToastAction, ToastKind, Toasts, Tooltip, alpha, modal_header,
};

use crate::closing::{KILL_STOPS_PROGRAMS, Kept, Work};
use crate::commands::{COMMANDS, CommandTarget, key_for, keymap, register_actions};
use crate::confirm::{ConfirmAction, ConfirmDialog, ConfirmEvent, HistoryList};
use crate::editor::{self, is_shell};
use crate::host_editor::{AfterSave, HostEditor, HostEditorEvent};
use crate::mux_listings;
use crate::mux_view::{MuxEvent, MuxManager};
use crate::panes::{Axis, PaneNode, divider_positions};
use crate::picker::{ItemAction, Picker, PickerEvent, PickerItem, PickerKind, RowTool};
use crate::plugins_view::PluginList;
use crate::prompt_dialog::PromptDialog;
use crate::restore::{self, PaneStep, RestoreStep, TabLayout};
use crate::search::{SearchEvent, SessionSearch, human_bytes};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::sftp_view::FileBrowser;
use crate::ssh_hosts::{self, HostBook, Source};
use crate::state::{AppState, Surfaces, after_settings_change, apply_theme, update_settings};
use crate::terminal_view::{LaunchRequest, TerminalView, TerminalViewEvent};
use crate::update::{self, Updater};
use crate::window_state;

#[path = "files.rs"]
mod files;
#[path = "host_upload.rs"]
mod host_upload;
#[path = "install_key.rs"]
mod install_key;
#[path = "overlays.rs"]
mod overlays;
#[path = "remote_tabs.rs"]
mod remote_tabs;
#[path = "sidebar.rs"]
mod sidebar;
#[path = "ssh_prompts.rs"]
mod ssh_prompts;
#[path = "status_bar.rs"]
mod status_bar;
#[path = "tab_bar.rs"]
mod tab_bar;
#[path = "tmux_native.rs"]
mod tmux_native;
#[path = "tunnel_events.rs"]
mod tunnel_events;

/// Longest path shown as a tab or sidebar label before it is cut down to its
/// last components.
const PATH_LABEL_MAX_CHARS: usize = 24;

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
    /// The name the user gave the tab, shown whichever pane is active.
    pub name: Option<String>,
}

impl Tab {
    pub fn views(&self) -> Vec<Entity<TerminalView>> {
        self.root.leaves()
    }

    /// The tab's name, or else the title of its active pane.
    pub fn title(&self, cx: &App) -> String {
        self.name.clone().unwrap_or_else(|| self.active.read(cx).title())
    }
}

enum Overlay {
    Picker(Entity<Picker>),
    Search(Entity<SessionSearch>),
    Confirm(Entity<ConfirmDialog>),
    Settings(Entity<SettingsView>),
    Mux(Entity<MuxManager>),
    Rename(Entity<TextInput>, Renaming),
    Plugins(Entity<PluginList>),
    HostEditor(Entity<HostEditor>),
    Files(Entity<FileBrowser>),
}

/// What the rename dialog names.
#[derive(Clone)]
enum Renaming {
    /// The tab of this id.
    Tab(usize),
    /// A session on a server.
    Session(redshell_app::remote::SessionRef),
}

pub struct Workspace {
    focus: FocusHandle,
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: usize,
    overlay: Option<Overlay>,
    overlay_sub: Option<Subscription>,
    /// ssh's questions for this window (see `ssh_prompts`), and the dialog
    /// of the one shown, drawn above any overlay.
    prompts: PromptQueue<AskpassRequest>,
    prompt: Option<(Entity<PromptDialog>, Subscription)>,
    /// The sticky toast of each notice ssh shows.
    notice_toasts: HashMap<RequestId, u64>,
    /// The open context menu (one at a time) and its dismiss subscription.
    menu: Option<(Entity<Menu>, Subscription)>,
    /// The file browsers that are open, or still transferring once closed,
    /// each with the subscription to its events (see `files`).
    files: Vec<(Entity<FileBrowser>, Subscription)>,
    preview_theme: Option<String>,
    toasts: Toasts,
    allow_close: bool,
    /// Set while saved tabs are being reopened, so each reopened tab doesn't
    /// rewrite the (still incomplete) open-tab list.
    restoring: bool,
    /// Id of the tab shown last time [`Self::activate`] ran.
    shown_tab: Option<usize>,
    recent: Vec<SessionRecord>,
    /// Visible sidebar sections when `recent` and the multiplexer sessions
    /// were last refreshed; a change refreshes them right away.
    sidebar_fetched: Vec<SidebarSection>,
    /// Sidebar width while its edge is being dragged; saved on release.
    sidebar_drag: Option<f32>,
    /// Px added to the configured font size in this window by Ctrl+= and
    /// Ctrl+-, see [`Self::set_font_zoom`].
    font_zoom: f32,
    appearance: WindowAppearance,
    view_subs: HashMap<EntityId, Subscription>,
    /// When each view was created: output right after that (a replayed
    /// scrollback, the first prompt) is not "new activity".
    born: HashMap<EntityId, Instant>,
    native: tmux_native::NativeState,
    remote: remote_tabs::RemoteState,
    ticks: u64,
    _tick: Task<()>,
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
            prompts: PromptQueue::default(),
            prompt: None,
            notice_toasts: HashMap::new(),
            menu: None,
            files: Vec::new(),
            preview_theme: None,
            toasts: Toasts::default(),
            allow_close: false,
            restoring: false,
            shown_tab: None,
            recent: Vec::new(),
            // What is shown at startup was not just turned on by the user.
            sidebar_fetched: cx.global::<AppState>().settings.appearance.visible_sidebar_sections().to_vec(),
            sidebar_drag: None,
            font_zoom: 0.0,
            appearance: window.appearance(),
            view_subs: HashMap::new(),
            born: HashMap::new(),
            native: Default::default(),
            remote: Default::default(),
            ticks: 0,
            _tick: tick,
        };

        if restore {
            this.restore_tabs(window, cx);
        }
        if let Some(id) = cx.global_mut::<AppState>().pending_recording.take() {
            this.open_recording(id, false, window, cx);
        }
        // A restored native tmux session brings its tabs once it is attached.
        if this.tabs.is_empty() && !this.native.is_attaching() {
            this.open_default_tab(window, cx);
        }
        let problems = cx.global::<AppState>().problems.clone();
        for p in problems {
            this.toasts.push(ToastKind::Error, "Configuration problem", Some(p));
        }
        this.refresh_sidebar_data(cx);
        // A user who chose WSL for tmux gets its sessions listed once.
        if cfg!(windows) && cx.global::<AppState>().settings.multiplexer.windows_backend == WindowsMuxBackend::Wsl {
            this.list_local_mux_sessions(cx);
        }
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
        view.update(cx, |view, cx| view.set_font_zoom(self.font_zoom, cx));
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
        self.add_tab(PaneNode::Leaf(view.clone()), view, None, window, cx);
    }

    /// Adds a tab of `root` after the active tab and shows it, with the pane
    /// `active` focused. Returns the tab's id.
    fn add_tab(
        &mut self,
        root: Panes,
        active: Entity<TerminalView>,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let insert_at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(insert_at, Tab { id, root, active, name });
        self.activate(insert_at, window, cx);
        self.persist(window, cx);
        id
    }

    /// Opens a local shell tab: the first tab of a window that has nothing
    /// else to show.
    fn open_default_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profile = cx.global::<AppState>().new_local_profile(None);
        self.open(LaunchRequest::new(profile), window, cx);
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
        if !self.modal_open() {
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

    /// Whether a dialog (an overlay or one of ssh's questions) has the
    /// keyboard instead of the panes.
    fn modal_open(&self) -> bool {
        self.overlay.is_some() || self.prompt.is_some()
    }

    /// Focuses ssh's question, else the open overlay, else the active pane.
    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((dialog, _)) = &self.prompt {
            return window.focus(&dialog.focus_handle(cx));
        }
        let handle = match &self.overlay {
            Some(Overlay::Picker(p)) => p.focus_handle(cx),
            Some(Overlay::Search(s)) => s.focus_handle(cx),
            Some(Overlay::Confirm(c)) => c.focus_handle(cx),
            Some(Overlay::Settings(s)) => s.focus_handle(cx),
            Some(Overlay::Mux(m)) => m.focus_handle(cx),
            Some(Overlay::Rename(input, _)) => input.focus_handle(cx),
            Some(Overlay::Plugins(p)) => p.focus_handle(cx),
            Some(Overlay::HostEditor(e)) => e.focus_handle(cx),
            Some(Overlay::Files(f)) => f.focus_handle(cx),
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

    /// The open pane `id`, in any tab.
    fn find_view(&self, id: EntityId) -> Option<Entity<TerminalView>> {
        self.tabs.iter().flat_map(Tab::views).find(|v| v.entity_id() == id)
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

    /// Moves the active tab one place left (`-1`) or right (`1`), if it can.
    fn move_active_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.active.checked_add_signed(step).filter(|&to| to < self.tabs.len()) else { return };
        self.tabs.swap(self.active, to);
        self.active = to;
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

    /// The full title of `tab`, a path in it with the home directory as `~`.
    fn tab_title(tab: &Tab, cx: &App) -> String {
        PathDisplay::user().tilde(&tab.title(cx)).into_owned()
    }

    /// The title of `tab` as the tab bar shows it (see [`Self::short_title`]).
    fn tab_label(tab: &Tab, cx: &App) -> String {
        PathDisplay::user().compact(&tab.title(cx), PATH_LABEL_MAX_CHARS)
    }

    /// The title of `view` as the tab bar shows it: a path with the home
    /// directory as `~`, and only its tail when it is long.
    fn short_title(view: &Entity<TerminalView>, cx: &App) -> String {
        PathDisplay::user().compact(&view.read(cx).title(), PATH_LABEL_MAX_CHARS)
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
        let mut profile = if is_shell(&profile) { profile } else { cx.global::<AppState>().default_profile() };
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

    /// Opens a new tab running what `view` runs. A shell starts in its
    /// directory; a local program that is not a shell (the config editor)
    /// gets the default shell there instead of a second copy of itself, and
    /// a native tmux tab gets a new window of its session.
    fn duplicate(&mut self, view: &Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_new_window(view.entity_id()) || self.remote_duplicate(view, window, cx) {
            return;
        }
        let v = view.read(cx);
        let mut p = match v.profile.kind {
            LaunchKind::Shell if !is_shell(&v.profile) => cx.global::<AppState>().default_profile(),
            _ => v.profile.clone(),
        };
        if p.kind == LaunchKind::Shell {
            p.command.cwd = v.current_dir();
        }
        self.open(LaunchRequest::new(p), window, cx);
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
        self.finish_view(&view, window, cx);
        let tab = &mut self.tabs[tab_index];
        tab.root.remove(&view);
        if tab.active.entity_id() == view_id {
            tab.active = tab.views()[0].clone();
        }
        self.activate(self.active, window, cx);
        self.persist(window, cx);
    }

    /// Ends a pane that is closing: its process, and the questions its ssh
    /// is still asking.
    fn finish_view(&mut self, view: &Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        view.read(cx).kill();
        self.view_subs.remove(&view.entity_id());
        self.born.remove(&view.entity_id());
        let session = view.read(cx).session;
        self.forget_prompts_of(session, window, cx);
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        for v in tab.views() {
            self.finish_view(&v, window, cx);
        }
        self.refresh_sidebar_data(cx);
        if self.tabs.is_empty() {
            // The last tab takes the window with it, unless a restored tmux
            // session is still attaching and brings tabs of its own.
            if self.native.is_attaching() {
                self.persist(window, cx);
            } else {
                self.close_window(window, cx);
            }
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

    // ----- closing ---------------------------------------------------------------

    /// Closes tab `index`, asking first when its policy says so. The only tab
    /// takes the window with it, so the window's policy decides for it.
    fn request_close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_request_close(index, window, cx) {
            return;
        }
        let Some(tab) = self.tabs.get(index) else { return };
        let work = Work::of(&tab.views(), cx);
        let safety = &cx.global::<AppState>().settings.safety;
        let last = self.tabs.len() == 1;
        let policy = if last { safety.confirm_close_window } else { safety.confirm_close_tab };
        if !work.asks(policy) {
            return self.remove_tab(index, window, cx);
        }
        let typed = safety.typed_confirmation.clone().filter(|_| last);
        let last_tab = match (last, cx.windows().len() <= 1) {
            (false, _) => None,
            (true, true) => Some("It is the last tab, so RedShell quits."),
            (true, false) => Some("It is the last tab, so the window closes."),
        };
        let summary = work.summary(Kept::Nothing);
        let body = [Some(summary.as_str()), last_tab, Self::kept(false, cx).sentence()].into_iter().flatten();
        let body = body.collect::<Vec<_>>().join(" ");
        let title = Self::tab_label(tab, cx);
        let action = ConfirmAction::CloseTab(tab.id);
        self.confirm(format!("Close “{title}”?"), body, "Close tab", action, typed, window, cx);
    }

    /// Closes one pane, asking first when a program runs in it (by default).
    /// The only pane of a tab closes the tab.
    fn request_close_pane(&mut self, view: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.views().contains(&view)) else { return };
        if self.tabs[index].views().len() == 1 {
            return self.request_close_tab(index, window, cx);
        }
        let work = Work::of(std::slice::from_ref(&view), cx);
        if !work.asks(cx.global::<AppState>().settings.safety.confirm_close_tab) {
            return self.remove_view(view.entity_id(), window, cx);
        }
        let title = Self::short_title(&view, cx);
        self.confirm(
            format!("Close pane “{title}”?"),
            work.summary(Self::kept(false, cx)),
            "Close pane",
            ConfirmAction::ClosePane(view.entity_id()),
            None,
            window,
            cx,
        );
    }

    /// What closing this window would end.
    fn work(&self, cx: &App) -> Work {
        self.tabs.iter().map(|t| Work::of(&t.views(), cx)).sum()
    }

    /// The workspaces of the other windows.
    fn other_workspaces<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a Workspace> {
        cx.windows()
            .into_iter()
            .filter_map(|handle| handle.downcast::<Workspace>()?.read(cx).ok())
            .filter(move |other| !std::ptr::eq(*other, self))
    }

    /// Whether open tabs come back on the next start.
    fn restores_tabs(cx: &App) -> bool {
        let state = cx.global::<AppState>();
        state.history.is_some() && state.settings.history.restore_tabs
    }

    /// What a close confirmation says is kept: the tabs when they `reopen`
    /// on the next start, otherwise their output while history is on.
    fn kept(reopen: bool, cx: &App) -> Kept {
        match (reopen, cx.global::<AppState>().history.is_some()) {
            (true, _) => Kept::Tabs,
            (false, true) => Kept::History,
            (false, false) => Kept::Nothing,
        }
    }

    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.work(cx) + self.other_workspaces(cx).map(|ws| ws.work(cx)).sum::<Work>();
        let safety = cx.global::<AppState>().settings.safety.clone();
        if !work.asks(safety.confirm_quit) {
            return self.quit(window, cx);
        }
        self.confirm(
            "Quit RedShell?",
            work.summary(Self::kept(Self::restores_tabs(cx), cx)),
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
        let work = self.work(cx);
        let safety = cx.global::<AppState>().settings.safety.clone();
        if !work.asks(safety.confirm_close_window) {
            self.persist_closing_window(window, cx);
            return true;
        }
        // Only the last window's tabs are reopened (see `persist_closing_window`).
        let restored = cx.windows().len() <= 1 && Self::restores_tabs(cx);
        self.confirm(
            "Close this window?",
            work.summary(Self::kept(restored, cx)),
            "Close window",
            ConfirmAction::CloseWindow,
            safety.typed_confirmation,
            window,
            cx,
        );
        false
    }

    /// Closes this window without asking. Closing the last window quits.
    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.allow_close = true;
        if cx.windows().len() <= 1 {
            self.quit(window, cx);
        } else {
            self.persist_closing_window(window, cx);
            window.remove_window();
        }
    }

    /// Saves the tabs and the window's place, then quits (see `main` for
    /// what runs on every quit).
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.persist(window, cx);
        window_state::save(window, cx);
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
                ConfirmEvent::Cancelled => match &action {
                    ConfirmAction::DeleteSession { reopen, session } => {
                        this.reopen_history(reopen.clone(), Some(*session), window, cx)
                    }
                    ConfirmAction::DeleteHost { name, from_editor: true } => {
                        this.open_host_editor(Some(name), window, cx)
                    }
                    ConfirmAction::DeleteFiles { browser, .. } => this.show_files(browser.clone(), window, cx),
                    _ => {}
                },
            }
        });
        self.set_overlay(Overlay::Confirm(dialog), Some(sub), window, cx);
    }

    /// Every paste (keys, right- and middle-click) ends here: several lines
    /// into a program without bracketed paste ask for confirmation first.
    fn paste_into(&mut self, view: &Entity<TerminalView>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let guard = cx.global::<AppState>().settings.safety.confirm_multiline_paste;
        if guard && text.trim_end().contains('\n') && !view.read(cx).bracketed_paste() {
            let lines = text.trim_end().lines().count();
            let preview: String = text.lines().take(6).collect::<Vec<_>>().join("\n");
            self.confirm(
                format!("Paste {lines} lines?"),
                preview,
                "Paste",
                ConfirmAction::Paste { view: view.entity_id(), text },
                None,
                window,
                cx,
            );
        } else {
            view.update(cx, |v, cx| {
                v.paste(&text);
                cx.notify();
            });
        }
    }

    fn on_confirmed(&mut self, action: ConfirmAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            ConfirmAction::CloseTab(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.remove_tab(i, window, cx);
                }
            }
            ConfirmAction::CloseTabs(ids) => self.close_tabs(&ids, window, cx),
            ConfirmAction::ClosePane(id) => self.remove_view(id, window, cx),
            ConfirmAction::CloseWindow => self.close_window(window, cx),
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
            // The pane it was meant for, even if another tab was picked
            // meanwhile; nothing is pasted once that pane is gone.
            ConfirmAction::Paste { view, text } => {
                if let Some(v) = self.find_view(view) {
                    v.update(cx, |v, cx| {
                        v.paste(&text);
                        cx.notify();
                    });
                }
            }
            ConfirmAction::KillMux { target, session } => self.kill_mux_session(target, session, cx),
            ConfirmAction::DeleteHost { name, .. } => ssh_hosts::delete(cx, &name),
            ConfirmAction::CreateKey { host } => self.install_key(&host, true, window, cx),
            ConfirmAction::DeleteFiles { browser, paths } => {
                self.show_files(browser.clone(), window, cx);
                browser.update(cx, |browser, cx| browser.delete(paths, cx));
            }
            ConfirmAction::KillServerSession(target) => self.kill_remote(target, cx),
            ConfirmAction::ReplaceServerHost { server, host } => self.replace_server_host(server, *host, cx),
        }
    }

    /// Kills a tmux/screen session off the UI thread (over SSH that is a full
    /// handshake), then reports the outcome and refreshes that target's list.
    fn kill_mux_session(&mut self, target: String, session: String, cx: &mut Context<Self>) {
        let Some(client) = cx.global::<AppState>().mux_client(&target) else { return };
        let kill = {
            let session = session.clone();
            cx.background_executor().spawn(async move { client.kill(&session) })
        };
        cx.spawn(async move |this, cx| {
            let result = kill.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.toasts.push(ToastKind::Success, format!("Killed {session}"), None),
                    Err(err) => this.toasts.push(ToastKind::Error, "Could not kill session", Some(format!("{err:#}"))),
                }
                mux_listings::refresh(&target, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ----- persistence -----------------------------------------------------------

    /// The tabs to reopen next start, each with the layout of its live panes
    /// (recordings are not reopened), and the sessions to reopen: those
    /// panes plus the saved panes of native tmux sessions still being
    /// re-attached (they come back as a tab each, see `restore::plan`).
    fn saved_tabs(&self, cx: &App) -> (Vec<SavedTab<TabLayout>>, Vec<SessionId>) {
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, tab)| {
                let root =
                    tab.root.clone().filter_map(|v| Some(v.read(cx)).filter(|v| !v.read_only).map(|v| v.session))?;
                let layout = TabLayout { root, active: tab.active.read(cx).session };
                Some(SavedTab { layout, name: tab.name.clone(), active: i == self.active })
            })
            .collect();
        let sessions = tabs.iter().flat_map(|t| t.layout.root.leaves()).chain(self.native.pending_sessions()).collect();
        (tabs, sessions)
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
        window_state::save(window, cx);
    }

    /// Saves the open tabs of every window; this window's go first (its
    /// active tab is the one shown next start) unless `include_self` is off.
    fn persist_tabs(&self, window: &Window, include_self: bool, cx: &mut App) {
        let Some(history) = cx.global::<AppState>().history.clone() else { return };
        let (mut tabs, mut sessions) = if include_self { self.saved_tabs(cx) } else { Default::default() };
        let me = window.window_handle().window_id();
        for handle in cx.windows() {
            if handle.window_id() == me {
                continue;
            }
            if let Some(ws) = handle.downcast::<Workspace>()
                && let Ok(other) = ws.read(cx)
            {
                let (t, s) = other.saved_tabs(cx);
                tabs.extend(t);
                sessions.extend(s);
            }
        }
        for v in self.tabs.iter().flat_map(Tab::views) {
            let v = v.read(cx);
            if let Some(cwd) = v.current_dir() {
                history.set_cwd(v.session, &cwd.display().to_string());
            }
        }
        if let Err(err) = history.set_open_tabs(&sessions, &tabs) {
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
        let saved = history.saved_tabs().unwrap_or_default();
        self.restoring = true;
        let mut shown = None;
        for step in restore::plan(records, saved) {
            let (panes, active_pane, name, active) = match step {
                RestoreStep::Tab { panes, active_pane, name, active } => (panes, active_pane, name, active),
                RestoreStep::Native { native, sessions } => {
                    self.restore_native(native, sessions, window, cx);
                    continue;
                }
            };
            let root = panes.map(|pane| self.restore_view(pane, replay, &history, window, cx));
            let views = root.leaves();
            let Some(first) = views.first().cloned() else { continue };
            let focused = views.into_iter().find(|v| v.read(cx).session == active_pane).unwrap_or(first);
            let id = self.add_tab(root, focused, name, window, cx);
            if active && shown.is_none() {
                shown = Some(id);
            }
        }
        self.restoring = false;
        if let Some(id) = shown {
            self.activate_tab_id(id, window, cx);
        }
        self.persist(window, cx);
    }

    /// Reopens one saved pane. `replay` is whether restored panes replay
    /// their scrollback (`history.restore_scrollback`).
    fn restore_view(
        &mut self,
        pane: PaneStep,
        replay: bool,
        history: &HistoryStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let request = match pane {
            PaneStep::Relaunch { record, last_cwd, replay: replays } => {
                let mut profile = record.profile.clone();
                if last_cwd && let Some(cwd) = record.cwd.as_ref().map(std::path::PathBuf::from).filter(|p| p.is_dir())
                {
                    profile.command.cwd = Some(cwd);
                }
                let prelude = (replay && replays).then(|| restore_prelude(history, &record));
                LaunchRequest { profile, session: Some(record.id), prelude, read_only: false }
            }
            PaneStep::Reattach { record, mux } => {
                let state = cx.global::<AppState>();
                // When the SSH host is gone from the settings, its saved
                // command still knows how to reach it.
                let profile = mux
                    .client(&state.settings.multiplexer, &state.ssh)
                    .map_or_else(|| record.profile.clone(), |client| client.reattach_profile(&mux.session));
                LaunchRequest { profile, session: Some(record.id), prelude: None, read_only: false }
            }
            PaneStep::Remote { record, target } => return self.remote_view(&target, Some(&record), window, cx),
        };
        self.make_view(request, window, cx)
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
                // Native tmux panes come and go with tmux's layout instead.
                let native = view.read(cx).terminal().is_some_and(|t| t.is_external());
                if !native && cx.global::<AppState>().settings.terminal.close_on_exit.closes(*code) {
                    self.remove_view(view.entity_id(), window, cx);
                }
            }
            TerminalViewEvent::CloseRequested => self.request_close_pane(view.clone(), window, cx),
            TerminalViewEvent::Activity => {
                if self.born.get(&view.entity_id()).is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                    view.update(cx, |v, _| v.has_activity = false);
                }
            }
            TerminalViewEvent::Bell => {}
            TerminalViewEvent::Paste(text) => self.paste_into(view, text.clone(), window, cx),
            TerminalViewEvent::Toast(kind, title, body) => self.toasts.push(*kind, title.clone(), body.clone()),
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
        if let Some(release) = Updater::take_pending(cx) {
            update::announce(&mut self.toasts, release);
            cx.notify();
        }
        if let Some(reason) = cx.global_mut::<AppState>().take_save_failure() {
            self.config_error_toast("Settings not saved", reason, cx);
            cx.notify();
        }
        if self.ticks.is_multiple_of(4) {
            let changed = cx.global_mut::<AppState>().poll_changes();
            if changed {
                self.reload_config(cx);
                cx.notify();
            }
            let appearance = window.appearance();
            if appearance != self.appearance {
                self.appearance = appearance;
                apply_theme(cx);
                cx.refresh_windows();
            }
            self.refresh_mux_sessions(false, cx);
        }
        let visible = cx.global::<AppState>().settings.appearance.visible_sidebar_sections();
        if self.ticks.is_multiple_of(40) || self.sidebar_fetched != visible {
            self.refresh_sidebar_data(cx);
        }
    }

    /// Reloads the data of the visible Recent and multiplexer sections.
    /// Hidden sections cost nothing: no history query, and no tmux/screen
    /// (or WSL) process is spawned.
    fn refresh_sidebar_data(&mut self, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        let visible = state.settings.appearance.visible_sidebar_sections();
        // Showing the section is a request to see its sessions.
        let mux_shown = visible.contains(&SidebarSection::Multiplexer)
            && !self.sidebar_fetched.contains(&SidebarSection::Multiplexer);
        self.sidebar_fetched = visible.to_vec();
        self.recent = match &state.history {
            Some(h) if visible.contains(&SidebarSection::Recent) => h.list_sessions(40, 0).unwrap_or_default(),
            _ => Vec::new(),
        };
        self.refresh_mux_sessions(mux_shown, cx);
    }

    fn apply_plugin_action(&mut self, plugin: &str, action: PluginAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            PluginAction::Open { profile } => self.open_profile(profile, window, cx),
            PluginAction::OpenProfile { id } => match cx.global::<AppState>().find_profile(&id) {
                Some(p) => self.open_profile(p, window, cx),
                None => self.toasts.push(
                    ToastKind::Error,
                    format!("{plugin} tried to open something that isn't available"),
                    None,
                ),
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

    /// Opens `overlay`. One of ssh's questions on screen keeps the keyboard:
    /// it is drawn above.
    fn set_overlay(
        &mut self,
        overlay: Overlay,
        sub: Option<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = Some(overlay);
        self.overlay_sub = sub;
        self.prune_files(cx);
        if self.prompt.is_some() {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.overlay_sub = None;
        self.prune_files(cx);
        if let Some(id) = self.preview_theme.take() {
            let state = cx.global::<AppState>();
            let theme = ActiveTheme::new(state.themes.resolve(&id).clone(), &state.settings.appearance);
            cx.set_global(theme);
            cx.refresh_windows();
        }
        self.activate(self.active, window, cx);
        if self.prompt.is_some() {
            self.restore_focus(window, cx);
        }
    }

    /// Shows `menu`, replacing any open one, until it is dismissed.
    fn open_menu(&mut self, menu: Entity<Menu>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&menu, |this, menu, _: &DismissEvent, cx| {
            if this.menu.as_ref().is_some_and(|(open, _)| *open == menu) {
                this.menu = None;
                cx.notify();
            }
        });
        self.menu = Some((menu, sub));
        cx.notify();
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
            match kind {
                PickerKind::History => p = p.with_item_actions(),
                PickerKind::SshHosts => p = p.with_tools("connect", &[RowTool::BrowseFiles, RowTool::Edit]),
                PickerKind::FileHosts => p = p.with_confirm("browse"),
                PickerKind::Tunnels => p = p.with_confirm("start or stop"),
                _ => {}
            }
            if let Some(id) = &select {
                p.select_id(id);
            }
            p
        });
        let sub = cx.subscribe_in(&picker, window, Self::on_picker_event);
        self.set_overlay(Overlay::Picker(picker), Some(sub), window, cx);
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
            PickerEvent::Confirmed { kind: PickerKind::Tunnels, id, .. } => self.toggle_tunnel(&id, cx),
            PickerEvent::Tool { id, tool, .. } => {
                let name = cx.global::<AppState>().find_profile(&id).map(|p| p.name);
                match tool {
                    RowTool::Edit => self.open_host_editor(name.as_deref(), window, cx),
                    RowTool::BrowseFiles => {
                        if let Some(name) = name {
                            self.browse_files(&name, window, cx);
                        }
                    }
                }
            }
            // Closing puts back the theme from before any preview; a picked
            // theme then applies through the settings (it may be the one
            // already set, or not the one shown while following the system).
            PickerEvent::Confirmed { kind, id, strong } => {
                self.close_overlay(window, cx);
                match kind {
                    PickerKind::Commands => self.run_command(&id, window, cx),
                    PickerKind::Launch | PickerKind::SshHosts => {
                        if let Some(p) = cx.global::<AppState>().find_profile(&id) {
                            self.open_profile(p, window, cx);
                        }
                    }
                    PickerKind::EditHost => {
                        let name = cx.global::<AppState>().find_profile(&id).map(|p| p.name);
                        self.open_host_editor(name.as_deref(), window, cx);
                    }
                    PickerKind::FileHosts => {
                        if let Some(p) = cx.global::<AppState>().find_profile(&id) {
                            self.browse_files(&p.name, window, cx);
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
                    PickerKind::ServerProfiles => self.remote_pick(&id, window, cx),
                    PickerKind::Fonts | PickerKind::Tunnels => {}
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

    /// Picker rows of `profiles`; an SSH host's subtitle names its group.
    fn profile_items(profiles: Vec<LaunchProfile>, cx: &App) -> Vec<PickerItem> {
        let ssh = &cx.global::<AppState>().ssh;
        profiles
            .into_iter()
            .map(|p| {
                let detail = if p.description.is_empty() { p.command.display() } else { p.description.clone() };
                let group = ssh.find(&p.name).filter(|_| p.kind == LaunchKind::Ssh).and_then(|h| h.host.group.as_ref());
                let subtitle = match group {
                    Some(group) => format!("{} · {group} · {detail}", p.kind.label()),
                    None => format!("{} · {detail}", p.kind.label()),
                };
                PickerItem {
                    icon: Some(p.kind.into()),
                    title: p.name.clone(),
                    subtitle,
                    dimmed: !p.available,
                    keywords: p.command.display(),
                    id: p.id,
                    ..Default::default()
                }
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
                    human_bytes(u64::try_from(r.bytes).unwrap_or(0))
                ),
                keywords: r.cwd.clone().unwrap_or_default(),
                ..Default::default()
            })
            .collect()
    }

    /// Sessions shown in a tab of any window (live, or a recording being viewed).
    fn open_sessions(&self, cx: &App) -> HashSet<SessionId> {
        std::iter::once(self)
            .chain(self.other_workspaces(cx))
            .flat_map(|ws| ws.tabs.iter().flat_map(Tab::views))
            .map(|v| v.read(cx).session)
            .collect()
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
                crate::open_window(Some(window), cx);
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

    /// Saves the recording of `view` as an asciicast file in the exports folder.
    fn export_session(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        let Some(h) = state.history.clone() else { return };
        let (id, title) = (view.read(cx).session, view.read(cx).title());
        let safe: String = title.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let path =
            state.paths.exports_dir().join(format!("{safe}-{}.cast", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        h.flush();
        match h.export_asciicast(id, &path) {
            Ok(()) => self.toasts.push(ToastKind::Success, "Session exported", Some(path.display().to_string())),
            Err(err) => self.toasts.push(ToastKind::Error, "Export failed", Some(format!("{err:#}"))),
        }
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
        let this = cx.entity().downgrade();
        let turn_on = ToastAction::new("Turn on", move |_, cx| {
            this.update(cx, |this, cx| this.turn_on_recording(cx)).ok();
        });
        self.toasts.push_with_action(
            ToastKind::Info,
            "Session history is off",
            Some("Turn recording on to search and restore sessions (applies after a restart).".into()),
            Some(turn_on),
        );
        cx.notify();
    }

    /// Turns session recording on, which takes effect after a restart.
    fn turn_on_recording(&mut self, cx: &mut Context<Self>) {
        update_settings(cx, |s| s.history.enabled = true);
        self.toasts.push(
            ToastKind::Success,
            "Recording turned on",
            Some("New sessions are recorded after RedShell restarts.".into()),
        );
        cx.notify();
    }

    /// Checks for updates now and reports the outcome, whatever it is.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let check = Updater::check_now(cx);
        cx.spawn(async move |this, cx| {
            let result = check.await;
            this.update(cx, |this, cx| {
                update::report(&mut this.toasts, result);
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        self.set_overlay(Overlay::Search(search), Some(sub), window, cx);
    }

    fn import_theme_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            self.toasts.push(
                ToastKind::Error,
                "Clipboard is empty",
                Some("Copy a theme's CSS on tweakcn.com first.".into()),
            );
            return;
        };
        let id = format!("imported-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let themes = redshell_theme::import_css(&text, &id, "Imported");
        if themes.is_empty() {
            self.toasts.push(
                ToastKind::Error,
                "No theme found in clipboard",
                Some("Copy a theme's CSS on tweakcn.com, then try again.".into()),
            );
            return;
        }
        let path = cx.global::<AppState>().paths.themes_dir().join(format!("{id}.css"));
        if let Err(err) = std::fs::write(&path, text) {
            self.toasts.push(ToastKind::Error, "Could not save theme", Some(err.to_string()));
            return;
        }
        let dark = themes.iter().find(|t| t.is_dark()).or(themes.first()).map(|t| t.id.clone()).unwrap_or_default();
        cx.global_mut::<AppState>().reload_themes();
        update_settings(cx, |s| s.appearance.theme = dark);
        self.toasts.push(ToastKind::Success, "Theme imported", Some(path.display().to_string()));
    }

    /// Re-reads config.toml and the themes, applies them and says how it
    /// went. A config.toml that doesn't load leaves the settings as they were.
    fn reload_config(&mut self, cx: &mut Context<Self>) {
        let reloaded = cx.global_mut::<AppState>().reload();
        after_settings_change(cx);
        match reloaded {
            Ok(()) => self.toasts.push(ToastKind::Info, "Configuration reloaded", None),
            Err(err) => self.config_error_toast("Configuration not reloaded", err, cx),
        }
    }

    /// An error toast about config.toml, with a button that opens it.
    fn config_error_toast(&mut self, title: &'static str, body: String, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let edit = ToastAction::new("Edit config file", move |window, cx| {
            this.update(cx, |this, cx| {
                this.close_overlay(window, cx);
                this.run_command("settings.edit_file", window, cx);
            })
            .ok();
        });
        self.toasts.push_with_action(ToastKind::Error, title, Some(body), Some(edit));
    }

    /// Sets this window's font size offset from Ctrl+= / Ctrl+-, kept within
    /// the allowed font sizes. Like Windows Terminal, the zoom is never saved,
    /// and resetting it returns to the configured size.
    fn set_font_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let base = cx.global::<AppState>().settings.appearance.font_size;
        self.font_zoom = AppearanceSettings::clamp_font_size(base + zoom) - base;
        for tab in &self.tabs {
            for view in tab.views() {
                view.update(cx, |view, cx| view.set_font_zoom(self.font_zoom, cx));
            }
        }
    }

    /// Opens config.toml in the terminal editor from `$VISUAL` / `$EDITOR`,
    /// or else with the system's handler for the file.
    fn edit_config_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = cx.global::<AppState>().paths.settings_file();
        let editor =
            ["VISUAL", "EDITOR"].into_iter().find_map(|key| std::env::var(key).ok().filter(|v| !v.trim().is_empty()));
        match editor::editor_profile(editor.as_deref(), &path, std::path::Path::is_file) {
            Some(profile) => self.open(LaunchRequest::new(profile), window, cx),
            None => cx.open_with_system(&path),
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
                .map(|d| match self.remote_banner(v, cx) {
                    // A server pane's banner stands above it.
                    Some(banner) => {
                        d.flex().flex_col().child(banner).child(div().relative().flex_1().min_h_0().child(v.clone()))
                    }
                    None => d.child(v.clone()),
                })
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
}

/// The install command from an unavailable agent's description
/// ("Not installed — npm install -g …"), when it is a runnable command.
fn install_command(description: &str) -> Option<String> {
    let hint = description.strip_prefix("Not installed — ")?.trim();
    (!hint.is_empty() && !hint.starts_with("see ")).then(|| hint.to_owned())
}

/// Recorded output (tail) + mode reset + a dim separator.
fn restore_prelude(history: &HistoryStore, record: &SessionRecord) -> Vec<u8> {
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
                    self.duplicate(&v, window, cx);
                }
            }
            "tab.rename" => self.open_rename(window, cx),
            "tab.next" => self.activate((self.active + 1) % self.tabs.len().max(1), window, cx),
            "tab.prev" => {
                self.activate((self.active + self.tabs.len().max(1) - 1) % self.tabs.len().max(1), window, cx)
            }
            "tab.move_left" => self.move_active_tab(-1, window, cx),
            "tab.move_right" => self.move_active_tab(1, window, cx),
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
            "pane.close" => {
                if let Some(view) = active_view {
                    self.request_close_pane(view, window, cx);
                }
            }
            "palette.commands" => self.open_command_palette(window, cx),
            "palette.launch" => {
                self.open_profile_picker(None, "Open", "Shells, agents, SSH hosts, plugin profiles…", window, cx)
            }
            "agent.launch" => self.open_profile_picker(
                Some(LaunchKind::Agent),
                "AI agents",
                "Claude Code, Codex, Gemini…",
                window,
                cx,
            ),
            "ssh.connect" => self.open_host_picker(PickerKind::SshHosts, window, cx),
            "ssh.add_host" => self.open_host_editor(None, window, cx),
            "ssh.edit_host" => self.open_host_picker(PickerKind::EditHost, window, cx),
            "ssh.tunnels" => self.open_tunnel_picker(window, cx),
            "ssh.files" => self.open_host_picker(PickerKind::FileHosts, window, cx),
            "theme.select" => self.open_theme_picker(window, cx),
            "theme.import_clipboard" => self.import_theme_from_clipboard(cx),
            "snippet.insert" => self.open_snippet_picker(window, cx),
            "session.search" => self.open_search("", window, cx),
            "session.history" => self.open_history_browser(window, cx),
            "session.export" => {
                if let Some(v) = active_view {
                    self.export_session(&v, cx);
                }
            }
            "session.restart" => self.restart_active(window, cx),
            "terminal.clear" => {
                if let Some(t) = active_view.as_ref().and_then(|v| v.read(cx).terminal().cloned()) {
                    t.clear_scrollback();
                }
            }
            "terminal.paste" => {
                if let (Some(v), Some(text)) = (active_view, cx.read_from_clipboard().and_then(|c| c.text())) {
                    self.paste_into(&v, text, window, cx);
                }
            }
            id if TerminalView::handles_command(id) => {
                let handled = active_view.is_some_and(|v| v.update(cx, |v, cx| v.run_command(id, window, cx)));
                if !handled {
                    // Lets the key that was bound to the command reach the program.
                    cx.propagate();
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
            "view.zoom_in" => self.set_font_zoom(self.font_zoom + 1.0, cx),
            "view.zoom_out" => self.set_font_zoom(self.font_zoom - 1.0, cx),
            "view.zoom_reset" => self.set_font_zoom(0.0, cx),
            "view.toggle_sidebar" => update_settings(cx, |s| s.appearance.show_sidebar = !s.appearance.show_sidebar),
            "view.toggle_fullscreen" => window.toggle_fullscreen(),
            "settings.open" => self.open_settings(window, cx),
            "settings.edit_file" => self.edit_config_file(window, cx),
            "settings.reload" => self.reload_config(cx),
            "settings.reveal" => {
                let dir = cx.global::<AppState>().paths.config_dir.clone();
                cx.reveal_path(&dir);
            }
            "mux.manage" => self.open_mux_manager(window, cx),
            "mux.attach_native" => self.open_native_picker(window, cx),
            "plugins.list" => self.open_plugin_list(window, cx),
            "app.new_window" => crate::open_window(Some(window), cx),
            "app.check_updates" => self.check_for_updates(cx),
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
        let surfaces = Surfaces::new(&a);

        let window_title = match self.tabs.get(self.active) {
            Some(tab) => format!("{} — RedShell", Self::tab_title(tab, cx)),
            None => "RedShell".to_owned(),
        };
        window.set_window_title(&window_title);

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
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .opacity(a.background_image_opacity)
                .child(img(path).size_full().object_fit(fit))
        });

        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                // Terminal base colour, then the image, then the panes (which
                // leave default-background cells unpainted).
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .bg(surfaces.terminal(t.theme.terminal.background))
                    .children(background)
                    .child(panes),
            )
            .when(a.tab_bar == TabBarPosition::Bottom, |d| d.child(self.render_bottom_tab_bar(cx)));

        let overlay: Option<AnyElement> = match &self.overlay {
            Some(Overlay::Picker(p)) => Some(p.clone().into_any_element()),
            Some(Overlay::Search(s)) => Some(s.clone().into_any_element()),
            Some(Overlay::Confirm(c)) => Some(c.clone().into_any_element()),
            Some(Overlay::Settings(s)) => Some(s.clone().into_any_element()),
            Some(Overlay::Mux(m)) => Some(m.clone().into_any_element()),
            Some(Overlay::Plugins(p)) => Some(p.clone().into_any_element()),
            Some(Overlay::HostEditor(e)) => Some(e.clone().into_any_element()),
            Some(Overlay::Files(f)) => Some(f.clone().into_any_element()),
            Some(Overlay::Rename(input, renaming)) => {
                let this = cx.entity().downgrade();
                let title = match renaming {
                    Renaming::Tab(_) => "Rename tab",
                    Renaming::Session(_) => "Rename session",
                };
                Some(
                    Modal::new("rename")
                        .top()
                        .width(px(420.))
                        .on_backdrop_click(move |w, cx| {
                            this.update(cx, |this, cx| this.close_overlay(w, cx)).ok();
                        })
                        .child(modal_header(title, None, cx))
                        .child(div().px(px(24.)).pb(px(20.)).pt(px(4.)).child(input.clone()))
                        .into_any_element(),
                )
            }
            None => None,
        };

        let root = div()
            .id("workspace")
            // `Overlay` switches the app's key bindings off while a modal or
            // a menu is open, wherever focus is (see `commands::binding_context`).
            .key_context(if self.modal_open() || self.menu.is_some() { "Workspace Overlay" } else { "Workspace" })
            .track_focus(&self.focus)
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_root_mouse_up))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(surfaces.window(ui.background))
            .text_color(ui.foreground)
            .font_family(t.ui_font.clone())
            .text_size(t.ui_size)
            .child(self.render_title_bar(a.tab_bar, window_title, cx))
            // Overlays cover the body only, so the title bar keeps moving,
            // minimising and closing the window while one is open.
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .when(a.show_sidebar, |d| d.child(self.render_sidebar(cx)))
                            .child(main)
                            .when(a.show_sidebar, |d| d.child(self.render_sidebar_handle(cx))),
                    )
                    .when(a.show_status_bar, |d| d.child(self.render_status_bar(window, cx)))
                    .children(overlay)
                    .children(self.prompt.as_ref().map(|(dialog, _)| dialog.clone()))
                    .when(!self.toasts.is_empty(), |d| d.child(self.toasts.render(cx))),
            )
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()));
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
