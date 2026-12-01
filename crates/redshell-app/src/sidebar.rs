//! The sidebar next to the panes: the sections listed in
//! `appearance.sidebar_sections`, in that order, and a handle on its right
//! edge that resizes it.

use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, DragMoveEvent, FontWeight, MouseButton, MouseUpEvent, SharedString, Window,
    div, px,
};
use redshell_core::display_path::PathDisplay;
use redshell_core::settings::{AppearanceSettings, SidebarSection};
use redshell_core::{LaunchKind, LaunchProfile, SessionId};
use redshell_history::SessionRecord;
use redshell_remote::MuxSession;
use redshell_ui::{Button, ButtonSize, ButtonVariant, IconName, ListItem, ThemeExt, alpha};

use super::{DragGhost, PATH_LABEL_MAX_CHARS, Workspace};
use crate::commands::CommandTarget;
use crate::mux_listings;
use crate::state::{AppState, Surfaces, update_settings};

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
            .child(
                div()
                    .id("sidebar-resize")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(5.))
                    .occlude()
                    .cursor_col_resize()
                    .hover(|s| s.bg(alpha(ui.ring, 0.35)))
                    .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| DragGhost))
                    .on_click(cx.listener(|_, ev: &ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            let default = AppearanceSettings::default().sidebar_width;
                            update_settings(cx, |s| s.appearance.sidebar_width = default);
                        }
                    })),
            )
            // Drag moves reach this listener wherever the pointer is; the
            // release is caught over the sidebar or anywhere else.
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
            SidebarSection::Hosts => {
                let hosts: Vec<_> = cx.global::<AppState>().profiles_of(LaunchKind::Ssh).cloned().collect();
                profile_rows(hosts, cx)
            }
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
                let title = paths.compact(&v.title(), PATH_LABEL_MAX_CHARS);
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
    /// visible. The timer lists a target only when it is due (see
    /// [`redshell_remote::MuxTarget::poll_interval`]); `on_request` (the user just showed the
    /// section) also lists one that is never polled, such as WSL.
    pub(super) fn refresh_mux_sessions(&self, on_request: bool, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        if !state.settings.appearance.visible_sidebar_sections().contains(&SidebarSection::Multiplexer) {
            return;
        }
        let local = state.local_mux();
        if !local.locally_available() {
            return;
        }
        match local.target.poll_interval(true) {
            _ if on_request => mux_listings::refresh("local", cx),
            Some(interval) => mux_listings::refresh_if_due("local", interval, cx),
            None => {}
        }
    }

    fn mux_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let listing = cx.global::<AppState>().mux_listings.get("local");
        let sessions: Vec<MuxSession> =
            listing.and_then(|l| l.sessions.as_ref()).into_iter().flatten().map(|l| l.session.clone()).collect();
        sessions
            .iter()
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
                    .into_any_element()
            })
            .collect()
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
    profiles
        .into_iter()
        .map(|p| {
            ListItem::new(SharedString::from(format!("side-{}", p.id)), p.name.clone())
                .icon(p.kind.into())
                .subtitle(p.description.clone())
                .dense(true)
                .dimmed(!p.available)
                .on_click(cx.listener(move |this, _, w, cx| this.open_profile(p.clone(), w, cx)))
                .into_any_element()
        })
        .collect()
}

/// The button at the right of a section header, if the section has one.
fn section_action(section: SidebarSection, cx: &mut Context<Workspace>) -> Option<Button> {
    let (id, icon, tooltip, command) = match section {
        SidebarSection::Sessions | SidebarSection::Shells => return None,
        SidebarSection::Agents => ("side-agent", IconName::Plus, "Launch an agent", "agent.launch"),
        SidebarSection::Hosts => ("side-ssh", IconName::Plus, "Connect to a host", "ssh.connect"),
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
        SidebarSection::Hosts => {
            ("No SSH hosts yet.", Some(hint_button("hint-ssh", "Add a host", "settings.edit_file", cx)))
        }
        // WSL is not polled; its sessions are listed when the manager opens.
        SidebarSection::Multiplexer if cx.global::<AppState>().local_mux().target.poll_interval(true).is_none() => (
            "Sessions are listed when you open the manager.",
            Some(hint_button("hint-mux", "Manage sessions", "mux.manage", cx)),
        ),
        SidebarSection::Multiplexer => ("No sessions running.", None),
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

/// Turns session recording on (it takes effect after a restart).
fn enable_recording_button(cx: &mut Context<Workspace>) -> Button {
    hint_button_base("hint-history", "Turn on").on_click(cx.listener(|this, _, _, cx| this.turn_on_recording(cx)))
}

fn hint_button_base(id: &'static str, label: &str) -> Button {
    Button::new(id).label(label.to_owned()).size(ButtonSize::Xs).variant(ButtonVariant::Outline)
}
