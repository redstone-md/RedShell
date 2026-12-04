//! Sessions of RedShell servers as tabs, and the sidebar's Servers section.
//!
//! A server session opens as a pane whose terminal is fed by its server's
//! client (see [`Servers`]) instead of a local PTY: snapshots and output go
//! straight into it, keys and the pane's size go back. The grid has the
//! size the server gives the session (the size of the client that typed
//! last), which follows this pane once it is typed into. The server's
//! terminal answers the program's queries, so this one does not.
//!
//! Closing the pane only detaches: the session keeps running on the server,
//! and killing it is a separate command. A pane whose session is gone
//! before it showed anything (a restored tab) closes and says so; one whose
//! session ends while it is shown keeps its last screen.
//!
//! This is a child module of `workspace` so it can manage tabs directly.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use futures::StreamExt as _;
use gpui::{FontWeight, Hsla, Pixels, Point, WeakEntity, WindowHandle};
use redshell_app::remote::{AttachmentId, ServerClient, SessionRef, Sink, runtime};
use redshell_protocol::{
    AgentState, Approval, ApprovalAnswer, ApprovalDecision, CreateSessionRequest, Profile, SessionInfo, SessionKind,
    Snapshot,
};
use redshell_terminal::{ExternalFeed, ExternalIo, GridSize};
use redshell_ui::{ActiveTheme, Badge, ListItem, MenuEntry, StyledExt as _};

use redshell_history::SessionRecord;

use super::*;
use crate::servers::{Server, ServerChange, ServerState, Servers};
use crate::terminal_view::ExternalBackend;

/// The terminal side of a server pane: keys and sizes go to the client.
struct PaneIo {
    client: Option<ServerClient>,
    attachment: OnceLock<AttachmentId>,
}

impl PaneIo {
    fn with(&self, f: impl FnOnce(&ServerClient, AttachmentId)) {
        if let (Some(client), Some(id)) = (&self.client, self.attachment.get()) {
            f(client, *id);
        }
    }
}

impl ExternalIo for PaneIo {
    fn write(&self, bytes: &[u8]) {
        self.with(|client, id| client.input(id, bytes));
    }

    fn resize(&self, size: GridSize) {
        self.with(|client, id| client.resize(id, size.cols, size.rows));
    }

    fn close(&self) {
        self.with(|client, id| client.detach(id));
    }

    fn sizes_grid(&self) -> bool {
        true
    }
}

/// Where a server pane's stream goes: straight into its terminal, on the
/// client's thread.
struct PaneSink {
    feed: ExternalFeed,
    /// Set by the first snapshot.
    drawn: Arc<AtomicBool>,
}

impl Sink for PaneSink {
    fn snapshot(&mut self, snapshot: &Snapshot) {
        self.drawn.store(true, Ordering::Release);
        self.feed.reset(snapshot.cols, snapshot.rows);
        self.feed.feed(snapshot.data.as_bytes());
    }

    fn output(&mut self, bytes: &[u8]) {
        self.feed.feed(bytes);
    }

    fn resized(&mut self, cols: u16, rows: u16) {
        self.feed.resize(cols, rows);
    }
}

/// A server pane of this window.
struct RemotePane {
    view: WeakEntity<TerminalView>,
    server: String,
    attachment: AttachmentId,
    drawn: Arc<AtomicBool>,
}

/// The server panes of one window.
#[derive(Default)]
pub(super) struct RemoteState {
    panes: Vec<RemotePane>,
    /// The server whose profiles the picker offers.
    picking: Option<String>,
}

impl Workspace {
    /// Shows `target` in a new tab, or the tab that has it already, in
    /// whichever window that is.
    pub(super) fn open_remote(&mut self, target: SessionRef, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.remote_tab(&target, cx) {
            return self.activate(index, window, cx);
        }
        let me = window.window_handle().window_id();
        let others: Vec<WindowHandle<Workspace>> = cx
            .windows()
            .into_iter()
            .filter(|w| w.window_id() != me)
            .filter_map(|w| w.downcast::<Workspace>())
            .collect();
        for handle in others {
            let shown = handle.update(cx, |ws, window, cx| {
                let index = ws.remote_tab(&target, cx)?;
                ws.activate(index, window, cx);
                window.activate_window();
                Some(())
            });
            if matches!(shown, Ok(Some(()))) {
                return;
            }
        }
        let view = self.remote_view(&target, None, window, cx);
        self.add_tab(PaneNode::Leaf(view.clone()), view, None, window, cx);
    }

    /// The tab of this window showing `target`.
    fn remote_tab(&self, target: &SessionRef, cx: &App) -> Option<usize> {
        let id = target.profile_id();
        self.tabs.iter().position(|tab| tab.views().iter().any(|v| v.read(cx).profile.id == id))
    }

    /// A pane attached to `target`; `restored` is the recording it
    /// continues (a restored pane), whose title it has until the server
    /// lists the session.
    pub(super) fn remote_view(
        &mut self,
        target: &SessionRef,
        restored: Option<&SessionRecord>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let server = Servers::get(&target.server, cx);
        let info = server.and_then(|s| s.session(&target.session)).cloned();
        let server_name = server.map_or_else(|| target.server.clone(), |s| s.name.clone());
        let client = server.and_then(Server::client).cloned();
        let profile = LaunchProfile {
            id: target.profile_id(),
            name: match (&info, restored) {
                (Some(info), _) => Server::session_title(info),
                (None, Some(record)) => record.title.clone(),
                (None, None) => "Server session".to_owned(),
            },
            kind: LaunchKind::Remote,
            description: match info.as_ref().and_then(|s| s.profile_name.clone()) {
                Some(profile) => format!("{profile} on {server_name}"),
                None => format!("On {server_name}"),
            },
            available: true,
            // No local process: a restored tab attaches its session again.
            command: CommandSpec::default(),
        };
        let io = Arc::new(PaneIo { client: client.clone(), attachment: OnceLock::new() });
        let drawn = Arc::new(AtomicBool::new(false));
        let backend = ExternalBackend {
            io: io.clone(),
            size: info.as_ref().map(|s| (s.cols, s.rows)),
            connect: Box::new({
                let (io, drawn, session) = (io.clone(), drawn.clone(), target.session.clone());
                move |feed| {
                    if let Some(client) = &io.client {
                        let id = client.attach(&session, None, Box::new(PaneSink { feed, drawn }));
                        let _ = io.attachment.set(id);
                    }
                }
            }),
        };
        let request = LaunchRequest { profile, session: restored.map(|r| r.id), prelude: None, read_only: false };
        let view = cx.new(|cx| {
            let mut v = TerminalView::with_backend(request, Some(backend), window, cx);
            // The folder is the server's, so the title is too: no local `cwd`.
            v.custom_title = info.and_then(|s| s.name);
            if client.is_none() {
                v.error = Some(format!("{server_name} is no longer one of your servers. Add it again in Settings."));
            }
            v
        });
        if let Some(&attachment) = io.attachment.get() {
            self.remote.panes.retain(|p| p.view.upgrade().is_some());
            let server = target.server.clone();
            self.remote.panes.push(RemotePane { view: view.downgrade(), server, attachment, drawn });
        }
        self.adopt_view(view, window, cx)
    }

    /// The session a pane shows, when it is a server's.
    fn remote_of(view: &Entity<TerminalView>, cx: &App) -> Option<SessionRef> {
        SessionRef::parse(&view.read(cx).profile.id)
    }

    /// Opens a new session like the one of server pane `view` (its profile
    /// or command, in its first folder). Returns `false` for other panes.
    pub(super) fn remote_duplicate(
        &mut self,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = Self::remote_of(view, cx) else { return false };
        let info = Servers::get(&target.server, cx).and_then(|s| s.session(&target.session));
        let request = info.map(|s| CreateSessionRequest {
            profile: s.profile.clone(),
            command: s.command.clone(),
            cwd: s.start_cwd.clone(),
            ..Default::default()
        });
        self.start_remote(target.server, request.unwrap_or_default(), window, cx);
        true
    }

    /// Starts a session on server `key` and opens it.
    fn start_remote(
        &mut self,
        key: String,
        mut request: CreateSessionRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = Servers::get(&key, cx).and_then(Server::api) else { return };
        // The size of the pane it will most likely get, so it starts there.
        if let Some(size) = self.active_view().and_then(|v| v.read(cx).grid_size()) {
            (request.cols, request.rows) = (Some(size.cols), Some(size.rows));
        }
        let starting = runtime::spawn(async move { api.create_session(&request).await });
        cx.spawn_in(window, async move |this, cx| {
            let started = starting.await;
            this.update_in(cx, |this, window, cx| match started {
                Ok(session) => {
                    let target = SessionRef::new(&key, &session.id);
                    Servers::started(&key, session, cx);
                    this.open_remote(target, window, cx);
                }
                Err(err) => this.toasts.push(ToastKind::Error, "Could not start the session", Some(err.to_string())),
            })
            .ok();
        })
        .detach();
    }

    /// Follows what windows have to show of the servers, for as long as the
    /// app runs.
    pub fn follow_servers(cx: &mut App) {
        let Some(mut changes) = Servers::take_changes(cx) else { return };
        cx.spawn(async move |cx| {
            while let Some(change) = changes.next().await {
                if cx.update(|cx| Self::server_changed(change, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn server_changed(change: ServerChange, cx: &mut App) {
        let windows: Vec<WindowHandle<Workspace>> =
            cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
        if let ServerChange::Attention { server, session, title, detail } = change {
            // Told once, in the window in front, unless it shows that session.
            let active = cx.active_window().map(|w| w.window_id());
            let Some(handle) = windows.iter().find(|w| Some(w.window_id()) == active).or(windows.first()) else {
                return;
            };
            let target = SessionRef::new(&server, &session);
            handle.update(cx, |ws, window, cx| ws.attention(target, title, detail, window, cx)).ok();
            return;
        }
        for handle in windows {
            handle
                .update(cx, |ws, window, cx| match &change {
                    ServerChange::Ended { server, attachment } => ws.remote_ended(server, *attachment, window, cx),
                    ServerChange::Sessions { server } => ws.follow_sessions(server, cx),
                    ServerChange::Attention { .. } => {}
                })
                .ok();
        }
    }

    /// A toast that a session not in front wants the user, with a button
    /// that shows it.
    fn attention(
        &mut self,
        target: SessionRef,
        title: String,
        detail: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_front = window.is_window_active()
            && self.active_view().is_some_and(|v| v.read(cx).profile.id == target.profile_id());
        if in_front {
            return;
        }
        let this = cx.entity().downgrade();
        let open = ToastAction::new("Open", move |window, cx| {
            this.update(cx, |this, cx| this.open_remote(target.clone(), window, cx)).ok();
        });
        self.toasts.push_with_action(ToastKind::Info, title, detail, Some(open));
        cx.notify();
    }

    /// Gives the panes of `server`'s sessions their title and name as the
    /// server lists them.
    fn follow_sessions(&mut self, server: &str, cx: &mut Context<Self>) {
        let Some(listed) = Servers::get(server, cx) else { return };
        let updates: Vec<(Entity<TerminalView>, SessionInfo)> = self
            .tabs
            .iter()
            .flat_map(|tab| tab.views())
            .filter_map(|view| {
                let target = Self::remote_of(&view, cx).filter(|t| t.server == server)?;
                Some((view, listed.session(&target.session)?.clone()))
            })
            .collect();
        for (view, session) in updates {
            view.update(cx, |view, cx| {
                view.profile.name = session.title;
                view.custom_title = session.name;
                cx.emit(TerminalViewEvent::TitleChanged);
                cx.notify();
            });
        }
    }

    /// A pane's session is gone. One that never showed it (a restored tab)
    /// closes and says so; one that did keeps its last screen, as ended.
    fn remote_ended(&mut self, server: &str, attachment: AttachmentId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.remote.panes.iter().position(|p| p.server == server && p.attachment == attachment) else {
            return;
        };
        let pane = self.remote.panes.remove(i);
        let Some(view) = pane.view.upgrade().filter(|_| !pane.drawn.load(Ordering::Acquire)) else { return };
        let title = view.read(cx).title();
        let name = Servers::get(server, cx).map_or_else(|| server.to_owned(), |s| s.name.clone());
        self.toasts.push(ToastKind::Info, format!("{title} is no longer on {name}"), None);
        // The last tab would take the window with it.
        if self.tabs.len() == 1 && self.tabs[0].views().len() == 1 {
            self.open_default_tab(window, cx);
        }
        self.remove_view(view.entity_id(), window, cx);
    }

    fn kill_remote_confirm(&mut self, target: SessionRef, window: &mut Window, cx: &mut Context<Self>) {
        let server = Servers::get(&target.server, cx);
        let title = server.and_then(|s| s.session(&target.session)).map(Server::session_title).unwrap_or_default();
        let name = server.map(|s| s.name.clone()).unwrap_or_default();
        self.confirm(
            format!("Kill “{title}”?"),
            format!("Its program on {name} is stopped, for every device attached to it."),
            "Kill session",
            ConfirmAction::KillServerSession(target),
            None,
            window,
            cx,
        );
    }

    /// Kills a server session; its tabs keep their last screen.
    pub(super) fn kill_remote(&mut self, target: SessionRef, cx: &mut Context<Self>) {
        let Some(api) = Servers::get(&target.server, cx).and_then(Server::api) else { return };
        let killing = runtime::spawn(async move { api.kill_session(&target.session).await });
        cx.spawn(async move |this, cx| {
            if let Err(err) = killing.await {
                this.update(cx, |this, cx| {
                    this.toasts.push(ToastKind::Error, "Could not kill the session", Some(err.to_string()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Names a server session, or gives it its title back when empty.
    pub(super) fn rename_remote(&mut self, target: SessionRef, name: &str, cx: &mut Context<Self>) {
        let Some(api) = Servers::get(&target.server, cx).and_then(Server::api) else { return };
        let name = Some(name.trim().to_owned()).filter(|n| !n.is_empty());
        let renaming = runtime::spawn(async move { api.rename_session(&target.session, name).await });
        cx.spawn(async move |this, cx| {
            if let Err(err) = renaming.await {
                this.update(cx, |this, cx| {
                    this.toasts.push(ToastKind::Error, "Could not rename the session", Some(err.to_string()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// What stands above server pane `view`: the approval its agent waits
    /// for, or what keeps it from its server.
    pub(super) fn remote_banner(&self, view: &Entity<TerminalView>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = Self::remote_of(view, cx)?;
        let server = Servers::get(&target.server, cx)?;
        if let Some(approval) = server.approval_of(&target.session).cloned() {
            return Some(self.approval_banner(target, approval, cx));
        }
        let (line, sign_in) = match &server.state {
            ServerState::Connected(_) | ServerState::Checking | ServerState::Connecting => return None,
            ServerState::Unreachable(_) => (format!("Reconnecting to {}…", server.name), false),
            ServerState::SignedOut { .. } => (format!("Signed out of {}.", server.name), true),
            other => (format!("{}: {}", server.name, other.label()), false),
        };
        let t = cx.theme().clone();
        let key = target.server;
        let action = sign_in.then(|| {
            Button::new("remote-banner-sign-in")
                .label("Sign in…")
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(move |this, _, window, cx| this.open_servers_settings(Some(&key), window, cx)))
        });
        Some(banner(&t, IconName::Cloud, t.ui().muted_foreground, line, None).children(action).into_any_element())
    }

    fn approval_banner(&self, target: SessionRef, approval: Approval, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let answer = |id: &'static str, label: &'static str, variant: ButtonVariant, decision: ApprovalDecision| {
            let (target, approval) = (target.clone(), approval.id.clone());
            Button::new(id)
                .label(label)
                .size(ButtonSize::Xs)
                .variant(variant)
                .on_click(cx.listener(move |this, _, _, cx| this.answer(&target, &approval, decision, cx)))
        };
        let buttons = [
            answer("approval-allow", "Allow", ButtonVariant::Primary, ApprovalDecision::Allow),
            answer("approval-deny", "Deny", ButtonVariant::Outline, ApprovalDecision::Deny),
            answer("approval-terminal", "Answer in terminal", ButtonVariant::Ghost, ApprovalDecision::Terminal),
        ];
        let summary = Some(approval.summary).filter(|s| !s.is_empty());
        banner(&t, IconName::Shield, t.ui().primary, approval.tool, summary).children(buttons).into_any_element()
    }

    /// Answers approval `id` of `target`'s session.
    fn answer(&mut self, target: &SessionRef, id: &str, decision: ApprovalDecision, cx: &mut Context<Self>) {
        let Some(api) = Servers::get(&target.server, cx).and_then(Server::api) else { return };
        let (id, answer) = (id.to_owned(), ApprovalAnswer { decision, message: None });
        let answering = runtime::spawn(async move { api.answer_approval(&id, &answer).await });
        cx.spawn(async move |this, cx| {
            if let Err(err) = answering.await {
                this.update(cx, |this, cx| {
                    this.toasts.push(ToastKind::Error, "Could not answer the approval", Some(err.to_string()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The menu of a server session in the sidebar.
    fn open_remote_menu(
        &mut self,
        target: SessionRef,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws = cx.entity().downgrade();
        let on = |f: fn(&mut Workspace, SessionRef, &mut Window, &mut Context<Workspace>)| {
            let target = target.clone();
            tab_bar::on_workspace(&ws, move |this, window, cx| f(this, target.clone(), window, cx))
        };
        let menu = Menu::build(window, cx, |menu| {
            menu.at(position)
                .entry(MenuEntry::new("Open", on(Self::open_remote)).icon(IconName::Terminal))
                .entry(MenuEntry::new("Rename…", on(Self::open_rename_remote)).icon(IconName::Pencil))
                .separator()
                .entry(MenuEntry::new("Kill…", on(Self::kill_remote_confirm)).icon(IconName::Trash))
        });
        self.open_menu(menu, cx);
    }

    /// The profiles of server `key` (shells, agents, SSH hosts), to start
    /// a session from.
    pub(super) fn open_remote_profiles(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = Servers::get(&key, cx) else { return };
        let Some(api) = server.api() else { return };
        let title = format!("New session on {}", server.name);
        self.remote.picking = Some(key);
        self.open_picker(PickerKind::ServerProfiles, &title, "Shell, agent or SSH host…", Vec::new(), None, window, cx);
        let Some(Overlay::Picker(picker)) = &self.overlay else { return };
        let picker = picker.downgrade();
        let listing = runtime::spawn(async move { api.profiles().await });
        cx.spawn(async move |this, cx| match listing.await {
            Ok(profiles) => {
                let items = profiles.into_iter().map(profile_item).collect();
                picker.update(cx, |p, cx| p.set_items(items, cx)).ok();
            }
            Err(err) => {
                this.update(cx, |this, cx| {
                    this.toasts.push(ToastKind::Error, "Could not list the server's profiles", Some(err.to_string()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// A profile was picked: start it on the server being picked for.
    pub(super) fn remote_pick(&mut self, profile: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.remote.picking.take() else { return };
        let request = CreateSessionRequest { profile: Some(profile.to_owned()), ..Default::default() };
        self.start_remote(key, request, window, cx);
    }

    /// Each server, then its sessions with what their agents are doing.
    pub(super) fn server_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let active = self.active_view().map(|v| v.read(cx).profile.id.clone());
        let servers: Vec<(String, String, ServerState, Vec<SessionInfo>)> = Servers::all(cx)
            .iter()
            .map(|s| (s.key.clone(), s.name.clone(), s.state.clone(), s.sessions.clone()))
            .collect();
        let mut rows = Vec::new();
        for (key, name, state, sessions) in servers {
            rows.push(self.server_header(&key, name, &state, cx));
            for session in sessions {
                let target = SessionRef::new(&key, &session.id);
                let selected = active.as_deref() == Some(target.profile_id().as_str());
                rows.push(self.session_row(target, &session, selected, cx));
            }
        }
        rows
    }

    /// A server's name, where it is when not connected, and "+" for a new
    /// session when it is.
    fn server_header(&self, key: &str, name: String, state: &ServerState, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let muted = t.ui().muted_foreground;
        let action = match state {
            ServerState::Connected(_) => {
                let key = key.to_owned();
                Button::new(SharedString::from(format!("side-server-new-{key}")))
                    .icon(IconName::Plus)
                    .size(ButtonSize::Xs)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("New session")
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_remote_profiles(key.clone(), window, cx)),
                    )
                    .into_any_element()
            }
            other => {
                let signed_out = matches!(other, ServerState::SignedOut { .. });
                let key = key.to_owned();
                div()
                    .id(SharedString::from(format!("side-server-state-{key}")))
                    .text_size(t.text_xs())
                    .text_color(alpha(muted, 0.8))
                    .cursor_pointer()
                    .child(other.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let sign_in = signed_out.then_some(key.as_str());
                        this.open_servers_settings(sign_in, window, cx);
                    }))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .pl(px(10.))
            .pr(px(4.))
            .text_size(t.text_xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(div().flex_1().min_w_0().truncate_line().child(name))
            .child(action)
            .into_any_element()
    }

    fn session_row(
        &self,
        target: SessionRef,
        session: &SessionInfo,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let subtitle: Vec<String> = [session.profile_name.clone(), session.cwd.clone()].into_iter().flatten().collect();
        let badge = state_badge(session).map(|(label, variant)| Badge::new(label).variant(variant));
        let (open, menu) = (target.clone(), target.clone());
        ListItem::new(SharedString::from(format!("side-{}", target.profile_id())), Server::session_title(session))
            .icon(match session.kind {
                SessionKind::Agent => IconName::Sparkles,
                SessionKind::Ssh => IconName::Server,
                SessionKind::Shell | SessionKind::Command => IconName::Terminal,
            })
            .subtitle(subtitle.join(" · "))
            .dense(true)
            .selected(selected)
            .dimmed(session.exit.is_some())
            .when_some(badge, ListItem::end)
            .on_click(cx.listener(move |this, _, window, cx| this.open_remote(open.clone(), window, cx)))
            .on_right_click(cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                // Keep the root from taking focus away from the menu.
                window.prevent_default();
                this.open_remote_menu(menu.clone(), ev.position, window, cx);
            }))
            .into_any_element()
    }

    /// Settings, at the Servers page, signing in to server `sign_in`.
    pub(super) fn open_servers_settings(&mut self, sign_in: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if let Some(Overlay::Settings(settings)) = &self.overlay {
            settings.update(cx, |settings, cx| settings.show_servers(sign_in, window, cx));
            settings.read(cx).focus_handle(cx).focus(window);
        }
    }
}

/// A slim bar above a pane: an icon, a line, maybe a muted second part,
/// then the caller's buttons.
fn banner(t: &ActiveTheme, icon: IconName, tint: impl Into<Hsla>, line: String, detail: Option<String>) -> gpui::Div {
    let ui = t.ui();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_none()
        .h(px(34.))
        .px(px(12.))
        .border_b_1()
        .border_color(ui.border)
        .bg(ui.muted)
        .text_size(t.text_sm())
        .child(Icon::new(icon).size(IconSize::Small).color(tint))
        .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(ui.foreground).child(line))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate_line()
                .font_family(t.mono_font.clone())
                .text_color(ui.muted_foreground)
                .children(detail),
        )
}

/// What a session's agent is doing, as its sidebar badge says it.
fn state_badge(session: &SessionInfo) -> Option<(&'static str, BadgeVariant)> {
    if session.exit.is_some() {
        return Some(("exited", BadgeVariant::Outline));
    }
    if session.pending_approvals > 0 {
        return Some(("needs approval", BadgeVariant::Destructive));
    }
    match session.agent_state? {
        AgentState::NeedsApproval => Some(("needs approval", BadgeVariant::Destructive)),
        AgentState::NeedsInput => Some(("needs input", BadgeVariant::Primary)),
        AgentState::Working => Some(("working", BadgeVariant::Secondary)),
        AgentState::Finished => Some(("finished", BadgeVariant::Success)),
        AgentState::Idle => None,
    }
}

fn profile_item(profile: Profile) -> PickerItem {
    let kind = match profile.kind {
        SessionKind::Agent => LaunchKind::Agent,
        SessionKind::Ssh => LaunchKind::Ssh,
        SessionKind::Shell | SessionKind::Command => LaunchKind::Shell,
    };
    let subtitle = match &profile.group {
        Some(group) => format!("{} · {group} · {}", kind.label(), profile.description),
        None => format!("{} · {}", kind.label(), profile.description),
    };
    PickerItem {
        icon: Some(kind.into()),
        title: profile.name,
        subtitle,
        dimmed: !profile.available,
        id: profile.id,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use redshell_protocol::ExitState;

    use super::*;

    fn session(agent_state: Option<AgentState>) -> SessionInfo {
        SessionInfo {
            id: "s1".into(),
            name: None,
            title: "claude".into(),
            kind: SessionKind::Agent,
            profile: Some("agent:claude".into()),
            profile_name: Some("Claude Code".into()),
            command: None,
            start_cwd: None,
            agent: Some("claude".into()),
            agent_state,
            last_message: None,
            cwd: None,
            cols: 80,
            rows: 24,
            created_at: 0,
            active_at: 0,
            last_line: None,
            exit: None,
            pending_approvals: 0,
        }
    }

    #[test]
    fn badges_put_what_waits_for_the_user_first() {
        assert_eq!(state_badge(&session(Some(AgentState::Working))).map(|b| b.0), Some("working"));
        assert_eq!(state_badge(&session(Some(AgentState::NeedsInput))).map(|b| b.0), Some("needs input"));
        assert_eq!(state_badge(&session(Some(AgentState::Idle))), None);
        assert_eq!(state_badge(&session(None)), None);
        let asking = SessionInfo { pending_approvals: 1, ..session(Some(AgentState::Working)) };
        assert_eq!(state_badge(&asking).map(|b| b.0), Some("needs approval"));
        let exited = SessionInfo { exit: Some(ExitState { code: Some(0), at: 1 }), ..asking };
        assert_eq!(state_badge(&exited).map(|b| b.0), Some("exited"));
    }
}
