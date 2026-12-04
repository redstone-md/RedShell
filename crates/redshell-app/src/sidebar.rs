//! The sidebar next to the panes: the sections listed in
//! `appearance.sidebar_sections`, in that order, and a handle on its right
//! edge that resizes it.

use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, DragMoveEvent, FontWeight, MouseButton, MouseUpEvent, Pixels, Point,
    SharedString, Window, div, px,
};
use redshell_core::display_path::PathDisplay;
use redshell_core::settings::{AppearanceSettings, SidebarSection};
use redshell_core::{LaunchKind, LaunchProfile, SessionId};
use redshell_history::SessionRecord;
use redshell_remote::TunnelState;
use redshell_remote::{MuxSession, MuxTarget};
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, ListItem, Menu, MenuEntry, StyledExt, ThemeExt,
    Tooltip, alpha,
};

use super::tab_bar::on_workspace;
use super::{DragGhost, PATH_LABEL_MAX_CHARS, Tab, Workspace};
use crate::commands::CommandTarget;
use crate::mux_listings::{self, ListingError, SidebarHost, sidebar_hosts};
use crate::ssh_hosts::{self, HostBook, Source};
use crate::state::{AppState, Surfaces, update_settings};
use crate::tunnels::Tunnels;

/// Drag payload of the sidebar's resize handle.
#[derive(Clone)]
struct SidebarResize;

impl Workspace {
    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let appearance = &cx.global::<AppState>().settings.appearance;
        let width = px(self.sidebar_drag.unwrap_or(appearance.sidebar_width));
        let surface = Surfaces::new(appearance).chrome(ui.sidebar);
        let sections = appearance.sidebar_sections.clone();
        let body: Vec<AnyElement> = sections.into_iter().map(|s| self.render_sidebar_section(s, cx)).collect();

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(width)
            .h_full()
            .bg(surface)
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
                    .child(command_button("side-search", IconName::Search, "Search sessions", "session.search", cx))
                    .child(command_button("side-settings", IconName::Settings, "Settings", "settings.open", cx)),
            )
            .child(div().id("sidebar-scroll").flex_1().overflow_y_scroll().px(px(6.)).pb(px(12.)).children(body))
            // Drag moves of the handle (see [`Self::render_sidebar_handle`])
            // reach this listener wherever the pointer is; the release is
            // caught over the sidebar or anywhere else.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<SidebarResize>, _, cx| {
                let width = AppearanceSettings::clamp_sidebar_width(
                    f32::from(ev.event.position.x - ev.bounds.origin.x).round(),
                );
                if this.sidebar_drag != Some(width) {
                    this.sidebar_drag = Some(width);
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(Self::finish_sidebar_resize))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_sidebar_resize))
    }

    /// The handle that resizes the sidebar: a strip straddling its right
    /// border, 3 px on either side. It is placed in the sidebar's parent
    /// after the panes so it lies above their edge (the terminal's padding)
    /// but below dialogs. Double-click restores the default width.
    pub(super) fn render_sidebar_handle(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const REACH: f32 = 3.;
        let ui = *cx.theme().ui();
        let appearance = &cx.global::<AppState>().settings.appearance;
        let width = self.sidebar_drag.unwrap_or(appearance.sidebar_width);
        div()
            .id("sidebar-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(width - REACH))
            .w(px(2. * REACH))
            .occlude()
            .cursor_col_resize()
            .hover(|s| s.bg(alpha(ui.ring, 0.35)))
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| DragGhost))
            .on_click(cx.listener(|_, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    let default = AppearanceSettings::default().sidebar_width;
                    update_settings(cx, |s| s.appearance.sidebar_width = default);
                }
            }))
    }

    /// Saves the width a drag of the sidebar edge left behind: once, on
    /// release, rather than on every move.
    fn finish_sidebar_resize(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(width) = self.sidebar_drag.take() {
            update_settings(cx, |s| s.appearance.sidebar_width = width);
        }
    }

    /// One section: its header, then its rows, or a short hint when it has none.
    fn render_sidebar_section(&self, section: SidebarSection, cx: &mut Context<Self>) -> AnyElement {
        let title: SharedString = match section {
            SidebarSection::Multiplexer => cx.global::<AppState>().local_mux().mux.program().into(),
            _ => section.label().into(),
        };
        let action = section_action(section, cx);
        let rows = match section {
            SidebarSection::Sessions => self.session_rows(cx),
            SidebarSection::Shells => {
                let shells: Vec<_> = cx
                    .global::<AppState>()
                    .all_profiles()
                    .iter()
                    .filter(|p| matches!(p.kind, LaunchKind::Shell | LaunchKind::Plugin))
                    .cloned()
                    .collect();
                profile_rows(shells, cx)
            }
            SidebarSection::Agents => {
                let agents: Vec<_> =
                    cx.global::<AppState>().profiles_of(LaunchKind::Agent).filter(|p| p.available).cloned().collect();
                profile_rows(agents, cx)
            }
            SidebarSection::Hosts => self.host_rows(cx),
            SidebarSection::Servers => self.server_rows(cx),
            SidebarSection::Multiplexer => self.mux_rows(cx),
            SidebarSection::Recent => self.recent_rows(cx),
        };
        let hint = if rows.is_empty() { empty_hint(section, cx) } else { None };
        div().child(section_header(title, action, cx)).children(rows).children(hint).into_any_element()
    }

    fn session_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let primary = cx.theme().ui().primary;
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let tab_id = tab.id;
                let v = tab.active.read(cx);
                let paths = PathDisplay::user();
                let title = Self::tab_label(tab, cx);
                // The folder, unless the title already is it.
                let sub = v
                    .cwd
                    .as_deref()
                    .map(|cwd| paths.compact(cwd, PATH_LABEL_MAX_CHARS))
                    .filter(|cwd| *cwd != title)
                    .unwrap_or_else(|| v.profile.description.clone());
                ListItem::new(("side-tab", tab.id), title)
                    .icon(v.kind().into())
                    .subtitle(sub)
                    .dense(true)
                    .selected(i == self.active)
                    .when(i != self.active && tab.views().iter().any(|v| v.read(cx).has_activity), |l| {
                        l.end(div().size(px(6.)).rounded_full().bg(primary))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.activate_tab_id(tab_id, w, cx)))
                    .into_any_element()
            })
            .collect()
    }

    /// Lists the sessions the multiplexer section shows, while it is
    /// visible: this computer's and those of the [`sidebar_hosts`]. The
    /// timer lists a target only when it is due (see
    /// [`MuxTarget::poll_interval`]); `on_request` (the user just showed the
    /// section) also lists those never polled, such as WSL.
    pub(super) fn refresh_mux_sessions(&self, on_request: bool, cx: &mut Context<Self>) {
        for (key, target, in_use) in self.mux_section_targets(cx) {
            match target.poll_interval(in_use) {
                _ if on_request => mux_listings::refresh(&key, cx),
                Some(interval) => mux_listings::refresh_if_due(&key, interval, cx),
                None => {}
            }
        }
    }

    /// Lists this computer's sessions now if the section shows them (WSL,
    /// which the timer never lists, once as a window opens).
    pub(super) fn list_local_mux_sessions(&self, cx: &mut Context<Self>) {
        if self.mux_section_targets(cx).iter().any(|(key, ..)| key == "local") {
            mux_listings::refresh("local", cx);
        }
    }

    /// The targets the multiplexer section lists, as keys with their
    /// target and whether they are in use: none while it is hidden, this
    /// computer when its multiplexer is there, and the [`sidebar_hosts`].
    fn mux_section_targets(&self, cx: &App) -> Vec<(String, MuxTarget, bool)> {
        let state = cx.global::<AppState>();
        if !state.settings.appearance.visible_sidebar_sections().contains(&SidebarSection::Multiplexer) {
            return Vec::new();
        }
        let local = state.local_mux();
        let local = local.locally_available().then(|| ("local".to_owned(), local.target, true));
        let hosts = self.sidebar_hosts(cx).into_iter().filter_map(|host| {
            let key = host.key();
            Some((key.clone(), state.mux_client(&key)?.target, host.in_use))
        });
        local.into_iter().chain(hosts).collect()
    }

    /// The SSH hosts whose sessions the sidebar shows, see [`sidebar_hosts`].
    fn sidebar_hosts(&self, cx: &App) -> Vec<SidebarHost> {
        let state = cx.global::<AppState>();
        let views: Vec<_> = self.tabs.iter().flat_map(Tab::views).collect();
        let profiles = views.iter().map(|v| &v.read(cx).profile);
        sidebar_hosts(profiles, &state.settings.multiplexer, &state.ssh)
    }

    /// This computer's sessions, then those of each SSH host under its
    /// name. A host whose listing failed shows why; one without sessions,
    /// or without the multiplexer, is left out.
    fn mux_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = cx.global::<AppState>();
        let known = |key: &str| {
            let listing = state.mux_listings.get(key);
            let sessions = listing.and_then(|l| l.sessions.as_ref()).into_iter().flatten();
            let error = listing.and_then(|l| l.error.as_ref()).filter(|e| !matches!(e, ListingError::NotInstalled(_)));
            (sessions.map(|l| l.session.clone()).collect::<Vec<_>>(), error.map(|e| e.message().to_owned()))
        };
        let local = known("local").0;
        let local_label = match state.local_mux().target {
            MuxTarget::Local => "This computer".to_owned(),
            other => other.label(),
        };
        let hosts: Vec<_> = self
            .sidebar_hosts(cx)
            .into_iter()
            .map(|host| {
                let key = host.key();
                let known = known(&key);
                (key, host.name, known)
            })
            .filter(|(_, _, (sessions, error))| !sessions.is_empty() || error.is_some())
            .collect();

        let mut rows = Vec::new();
        if !hosts.is_empty() && !local.is_empty() {
            rows.push(group_label(local_label, cx));
        }
        rows.extend(local.iter().map(|s| mux_row("local", s, cx)));
        if local.is_empty() && hosts.iter().all(|(_, _, (sessions, _))| sessions.is_empty()) {
            rows.extend(empty_hint(SidebarSection::Multiplexer, cx));
        }
        for (key, name, (sessions, error)) in hosts {
            rows.push(group_label(name, cx));
            rows.extend(sessions.iter().map(|s| mux_row(&key, s, cx)));
            rows.extend(error.map(|e| muted_line(e, cx)));
        }
        rows
    }

    /// The SSH hosts under their groups, those without one first. A right
    /// click opens the host's menu.
    fn host_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = cx.global::<AppState>();
        let hosts: Vec<_> = state
            .profiles_of(LaunchKind::Ssh)
            .map(|p| (state.ssh.find(&p.name).and_then(|h| h.host.group.clone()), p.clone()))
            .collect();
        let mut rows = Vec::new();
        for (group, hosts) in ssh_hosts::grouped(hosts) {
            rows.extend(group.map(|group| group_label(group, cx)));
            rows.extend(hosts.into_iter().map(|p| {
                let name = p.name.clone();
                let tunnels = tunnel_indicator(Tunnels::up_on(&name, cx), cx);
                profile_row(p, cx)
                    .when_some(tunnels, ListItem::end)
                    .on_right_click(cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        // Keep the root from taking focus away from the menu.
                        window.prevent_default();
                        this.open_host_menu(&name, ev.position, window, cx);
                    }))
                    .into_any_element()
            }));
        }
        rows
    }

    /// The right-click menu of SSH host `name`: connect, browse its files, edit, duplicate,
    /// start and stop its port forwards, install the user's key on it, and
    /// delete it (or reset it to its `~/.ssh/config` entry). A host only in
    /// `~/.ssh/config` can't be deleted.
    fn open_host_menu(&mut self, name: &str, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let book = HostBook::load(cx);
        let Some(source) = book.source(name) else { return };
        let ws = cx.entity().downgrade();
        let on = |f: fn(&mut Workspace, &str, &mut Window, &mut Context<Workspace>)| {
            let name = name.to_owned();
            on_workspace(&ws, move |this, window, cx| f(this, &name, window, cx))
        };
        let remove = matches!(source, Source::Saved(_)).then(|| {
            let reset = book.alias(name).is_some();
            let (label, icon) =
                if reset { ("Reset to ~/.ssh/config", IconName::Reset) } else { ("Delete…", IconName::Trash) };
            let name = name.to_owned();
            let confirm = on_workspace(&ws, move |this, window, cx| {
                this.confirm_remove_host(name.clone(), reset, false, window, cx)
            });
            MenuEntry::new(label, confirm).icon(icon)
        });
        let forwards: Vec<_> = Tunnels::of_host(name, cx)
            .into_iter()
            .map(|entry| {
                let detail = match &entry.state {
                    TunnelState::Failed(reason) => format!("Failed: {reason}"),
                    state => format!("{} · {}", entry.forward.route(), state.label()),
                };
                let key = entry.key.clone();
                MenuEntry::new(entry.forward.title(), move |_, cx| Tunnels::toggle(&key, cx))
                    .detail(Some(detail))
                    .checked(entry.state.is_active())
            })
            .collect();
        // Only a host with forwards has the submenu.
        let forwards = (!forwards.is_empty())
            .then(|| MenuEntry::submenu("Port Forwarding", forwards).icon(IconName::ArrowRightLeft));
        let send = self.send_host_menu(name, cx);
        let menu = Menu::build(window, cx, |menu| {
            let menu = menu
                .at(position)
                .entry(MenuEntry::new("Connect", on(Self::connect_host)).icon(IconName::Terminal))
                .entry(MenuEntry::new("Browse Files…", on(Self::browse_files)).icon(IconName::Folder))
                .entry(
                    MenuEntry::new("Edit…", on(|this, name, window, cx| this.open_host_editor(Some(name), window, cx)))
                        .icon(IconName::Pencil),
                )
                .entry(
                    MenuEntry::new("Duplicate", on(|_, name, _, cx| _ = ssh_hosts::duplicate(cx, name)))
                        .icon(IconName::Copy),
                )
                .entries(forwards)
                .entries(send)
                .entry(
                    MenuEntry::new(
                        "Install Key on Server…",
                        on(|this, name, window, cx| this.install_key(name, false, window, cx)),
                    )
                    .icon(IconName::KeyRound),
                );
            match remove {
                Some(remove) => menu.separator().entry(remove),
                None => menu,
            }
        });
        self.open_menu(menu, cx);
    }

    fn recent_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open_now = self.open_sessions(cx);
        recent_entries(self.recent.clone(), &open_now)
            .into_iter()
            .map(|r| {
                let id = r.id;
                ListItem::new(SharedString::from(format!("recent-{}", r.id)), r.title.clone())
                    .icon(IconName::History)
                    .subtitle(format!("{} · {}", r.profile.name, r.started().format("%b %d %H:%M")))
                    .dense(true)
                    .on_click(cx.listener(move |this, _, w, cx| this.open_recording(id, false, w, cx)))
                    .into_any_element()
            })
            .collect()
    }
}

/// Rows that open a launch profile when clicked.
fn profile_rows(profiles: impl IntoIterator<Item = LaunchProfile>, cx: &mut Context<Workspace>) -> Vec<AnyElement> {
    profiles.into_iter().map(|p| profile_row(p, cx).into_any_element()).collect()
}

/// A row that opens `p` when clicked.
fn profile_row(p: LaunchProfile, cx: &mut Context<Workspace>) -> ListItem {
    ListItem::new(SharedString::from(format!("side-{}", p.id)), p.name.clone())
        .icon(p.kind.into())
        .subtitle(p.description.clone())
        .dense(true)
        .dimmed(!p.available)
        .on_click(cx.listener(move |this, _, w, cx| this.open_profile(p.clone(), w, cx)))
}

/// A multiplexer session on target `key`; clicking attaches it in a new
/// tab, as the session manager's Attach does.
fn mux_row(key: &str, s: &MuxSession, cx: &mut Context<Workspace>) -> AnyElement {
    let (key, name) = (key.to_owned(), s.name.clone());
    ListItem::new(SharedString::from(format!("mux-{key}-{name}")), s.name.clone())
        .icon(IconName::LayoutGrid)
        .subtitle(format!(
            "{} window{}{}",
            s.windows,
            if s.windows == 1 { "" } else { "s" },
            if s.attached { " · attached" } else { "" }
        ))
        .dense(true)
        .on_click(cx.listener(move |this, _, w, cx| {
            if let Some(client) = cx.global::<AppState>().mux_client(&key) {
                this.open_profile(client.attach_profile(&name), w, cx);
            }
        }))
        .into_any_element()
}

/// The mark of a host with `up` tunnels up, if it has any.
fn tunnel_indicator(up: usize, cx: &App) -> Option<AnyElement> {
    let color = cx.theme().ui().chart_2;
    let tip = if up == 1 { "1 tunnel up".to_owned() } else { format!("{up} tunnels up") };
    (up > 0).then(|| {
        div()
            .id("tunnels-up")
            .tooltip(Tooltip::text(tip))
            .child(Icon::new(IconName::ArrowRightLeft).size(IconSize::XSmall).color(color))
            .into_any_element()
    })
}

/// A muted heading: a machine above its sessions, a group above its hosts.
fn group_label(text: String, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .px(px(10.))
        .pt(px(6.))
        .pb(px(2.))
        .text_size(t.text_xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.ui().muted_foreground)
        .truncate_line()
        .child(SharedString::from(text))
        .into_any_element()
}

/// One muted line, cut off at the sidebar's edge (a host that could not be listed).
fn muted_line(text: String, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .px(px(10.))
        .py(px(2.))
        .text_size(t.text_xs())
        .text_color(alpha(t.ui().muted_foreground, 0.8))
        .truncate_line()
        .child(SharedString::from(text))
        .into_any_element()
}

/// The button at the right of a section header, if the section has one.
fn section_action(section: SidebarSection, cx: &mut Context<Workspace>) -> Option<Button> {
    let (id, icon, tooltip, command) = match section {
        SidebarSection::Sessions | SidebarSection::Shells => return None,
        SidebarSection::Agents => ("side-agent", IconName::Plus, "Launch an agent", "agent.launch"),
        SidebarSection::Hosts => ("side-ssh", IconName::Plus, "Add a host", "ssh.add_host"),
        SidebarSection::Servers => {
            let button = Button::new("side-servers").icon(IconName::Ellipsis).size(ButtonSize::Xs);
            return Some(button.variant(ButtonVariant::Ghost).tooltip("Servers").on_click(open_servers(cx)));
        }
        SidebarSection::Multiplexer => ("side-mux", IconName::Ellipsis, "Manage sessions", "mux.manage"),
        SidebarSection::Recent => ("side-hist", IconName::Ellipsis, "Browse history", "session.history"),
    };
    Some(command_button(id, icon, tooltip, command, cx))
}

/// What an empty section says instead of rows. Sections that are never
/// meaningfully empty (open tabs, shells) say nothing.
fn empty_hint(section: SidebarSection, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    let (text, action) = match section {
        SidebarSection::Sessions | SidebarSection::Shells => return None,
        SidebarSection::Agents => {
            ("No agents installed.", Some(hint_button("hint-agents", "Install an agent", "agent.launch", cx)))
        }
        SidebarSection::Hosts => ("No SSH hosts yet.", Some(hint_button("hint-ssh", "Add a host", "ssh.add_host", cx))),
        SidebarSection::Servers => {
            ("No servers yet.", Some(hint_button_base("hint-servers", "Add a server").on_click(open_servers(cx))))
        }
        // WSL is not polled; its sessions are listed when the manager opens.
        SidebarSection::Multiplexer if cx.global::<AppState>().local_mux().target.poll_interval(true).is_none() => (
            "Sessions are listed when you open the manager.",
            Some(hint_button("hint-mux", "Manage sessions", "mux.manage", cx)),
        ),
        SidebarSection::Multiplexer => ("No sessions running here or on the hosts you're connected to.", None),
        SidebarSection::Recent if !cx.global::<AppState>().settings.history.enabled => {
            ("Recording is off.", Some(enable_recording_button(cx)))
        }
        SidebarSection::Recent => ("Closed sessions show up here.", None),
    };
    Some(sidebar_hint(text, action, cx))
}

/// Muted uppercase section title with an optional action on the right.
fn section_header(title: SharedString, action: Option<Button>, cx: &App) -> impl IntoElement {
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
        .child(title.to_uppercase())
        .children(action)
}

/// Small ghost icon button running a command.
fn command_button(
    id: &'static str,
    icon: IconName,
    tooltip: &'static str,
    command: &'static str,
    cx: &mut Context<Workspace>,
) -> Button {
    Button::new(id)
        .icon(icon)
        .size(ButtonSize::Xs)
        .variant(ButtonVariant::Ghost)
        .tooltip(tooltip)
        .on_click(cx.listener(move |this, _, w, cx| this.run_command(command, w, cx)))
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

/// Muted one-line text with an optional action, for empty sidebar sections.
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
        .child(SharedString::from(text.to_owned()))
        .children(action)
        .into_any_element()
}

/// Small outline button running a command, for sidebar hints.
fn hint_button(id: &'static str, label: &str, command: &'static str, cx: &mut Context<Workspace>) -> Button {
    hint_button_base(id, label).on_click(cx.listener(move |this, _, w, cx| this.run_command(command, w, cx)))
}

/// A click handler opening Settings at the Servers page.
fn open_servers(cx: &mut Context<Workspace>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(|this, _, window, cx| this.open_servers_settings(None, window, cx))
}

/// Turns session recording on (it takes effect after a restart).
fn enable_recording_button(cx: &mut Context<Workspace>) -> Button {
    hint_button_base("hint-history", "Turn on").on_click(cx.listener(|this, _, _, cx| this.turn_on_recording(cx)))
}

fn hint_button_base(id: &'static str, label: &str) -> Button {
    Button::new(id).label(label.to_owned()).size(ButtonSize::Xs).variant(ButtonVariant::Outline)
}
