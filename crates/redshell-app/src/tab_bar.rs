//! The title bar and the tab strip (one chip per tab plus the new-tab
//! buttons). The strip sits in the title bar, or in its own bar under the
//! panes when `appearance.tab_bar = "bottom"`.

use gpui::{Hsla, MouseDownEvent, Pixels, Point, WeakEntity};
use redshell_ui::{Menu, MenuEntry, StyledExt, TitleBar, pretty_keys};

use super::*;

/// Tabs share one width, shrinking from the maximum towards the minimum as
/// more open; past that the strip scrolls.
const TAB_MIN_WIDTH: Pixels = px(100.);
const TAB_MAX_WIDTH: Pixels = px(240.);
/// Longest path shown in a tab before it is cut down to its last components.
const PATH_LABEL_MAX_CHARS: usize = 24;
const SEPARATORS: [char; 2] = ['/', '\\'];

/// Drag payload of a tab in the tab bar; also renders the drag preview.
#[derive(Debug, Clone)]
struct DraggedTab {
    id: usize,
    icon: IconName,
    label: SharedString,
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
            .max_w(TAB_MAX_WIDTH)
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
            .child(div().min_w_0().truncate_line().child(self.label.clone()))
    }
}

impl Workspace {
    /// The window's title bar: the sidebar toggle, then the tab strip when
    /// tabs sit at the top, or else the window title.
    pub(super) fn render_title_bar(
        &self,
        position: TabBarPosition,
        window_title: String,
        cx: &mut Context<Self>,
    ) -> TitleBar {
        let chrome = chrome_surface(cx);
        let bar = TitleBar::new().background(chrome).child(self.sidebar_toggle(cx));
        match position {
            TabBarPosition::Top => bar.child(self.render_tab_strip(cx)),
            TabBarPosition::Bottom | TabBarPosition::Hidden => bar.title(window_title),
        }
    }

    /// The tab strip in its own bar under the panes.
    pub(super) fn render_bottom_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ui = *cx.theme().ui();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(TitleBar::HEIGHT)
            .px(px(8.))
            .bg(chrome_surface(cx))
            .border_t_1()
            .border_color(ui.border)
            .child(self.render_tab_strip(cx))
    }

    fn sidebar_toggle(&self, cx: &mut Context<Self>) -> Button {
        let settings = &cx.global::<AppState>().settings;
        let tooltip = match key_for("view.toggle_sidebar", &keymap(&settings.keybindings)) {
            Some(keys) => format!("Toggle sidebar ({})", pretty_keys(&keys)),
            None => "Toggle sidebar".to_owned(),
        };
        Button::new("toggle-sidebar")
            .icon(IconName::PanelLeft)
            .size(ButtonSize::Icon)
            .variant(ButtonVariant::Ghost)
            .tooltip(tooltip)
            .on_click(cx.listener(|this, _, window, cx| {
                this.run_command("view.toggle_sidebar", window, cx);
                // The click took focus from the pane; give it back.
                this.restore_focus(window, cx);
            }))
    }

    /// While an overlay is open the tab strip only switches tabs (the title
    /// bar stays clickable): closing, renaming or opening something would
    /// replace the overlay and lose what was typed into it.
    fn strip_switches_only(&self) -> bool {
        self.overlay.is_some()
    }

    /// Scrolling tabs followed by the new-tab buttons, which stay in view
    /// however many tabs are open.
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let switches_only = self.strip_switches_only();
        let home = dirs::home_dir();
        let home = home.as_deref().and_then(std::path::Path::to_str);
        let labels: Vec<String> = self.tabs.iter().map(|tab| tab_label(&tab.active.read(cx).title(), home)).collect();
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .zip(&labels)
            .enumerate()
            .map(|(i, (tab, label))| self.render_tab(i, tab, label, &labels, cx))
            .collect();
        div()
            .flex()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("tab-bar")
                    .flex()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                Button::new("new-tab")
                    .icon(IconName::Plus)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .disabled(switches_only)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("tab.new", w, cx))),
            )
            .child(
                Button::new("launch")
                    .icon(IconName::ChevronDown)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .disabled(switches_only)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("palette.launch", w, cx))),
            )
    }

    /// One tab chip. `labels` are the shown labels of all tabs, used to tell
    /// same-labelled tabs apart.
    fn render_tab(
        &self,
        i: usize,
        tab: &Tab,
        label: &str,
        labels: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let active = i == self.active;
        let view = tab.active.read(cx);
        let title = view.title();
        // Tabs with the same label get their position (the Go to Tab N
        // shortcut) as a quiet suffix so they can be told apart.
        let duplicate = labels.iter().filter(|l| *l == label).count() > 1;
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
        let tooltip = Tooltip::with_meta(title, Some(tip_meta));
        let label = SharedString::from(label.to_owned());
        let dragged = DraggedTab { id: tab_id, icon: kind.into(), label: label.clone() };
        div()
            .id(("tab", tab.id))
            .group("tab")
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .w(TAB_MAX_WIDTH)
            .min_w(TAB_MIN_WIDTH)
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
            // The tooltip would cover a menu opened over the tab.
            .when(self.menu.is_none(), |d| d.tooltip(tooltip))
            .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
            .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(alpha(ui.primary, 0.12)).border_color(ui.ring))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    this.move_tab(dragged.id, tab_id, window, cx)
                }),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                this.activate_tab_id(tab_id, window, cx);
                if ev.click_count() >= 2 && !this.strip_switches_only() {
                    this.run_command("tab.rename", window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    // Keep the root from taking focus away from the menu.
                    window.prevent_default();
                    if !this.strip_switches_only() {
                        this.open_tab_menu(tab_id, ev.position, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    // Keep the root from taking focus away from the
                    // confirmation that is about to open.
                    window.prevent_default();
                    if let Some(i) = this.tab_index(tab_id).filter(|_| !this.strip_switches_only()) {
                        this.request_close_tab(i, window, cx)
                    }
                }),
            )
            .child(Icon::new(kind.into()).color(if active { ui.primary } else { ui.muted_foreground }))
            .child(div().flex_1().min_w_0().truncate_line().child(label))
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
            .when(activity && !active, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(ui.primary)))
            .when(exited, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(ui.muted_foreground)))
            .child(
                div()
                    .id(("close", tab.id))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .rounded(t.radius_sm())
                    .text_color(ui.muted_foreground)
                    // Inactive tabs leave the room to their title and show
                    // the button over its end on hover.
                    .when(!active, |d| {
                        d.absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .bg(ui.accent)
                            .invisible()
                            .group_hover("tab", |s| s.visible())
                    })
                    .hover(|s| s.bg(ui.accent).text_color(ui.foreground))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(i) = this.tab_index(tab_id).filter(|_| !this.strip_switches_only()) {
                            this.request_close_tab(i, window, cx)
                        }
                    }))
                    .child(Icon::new(IconName::Close).size(IconSize::XSmall)),
            )
    }

    /// The right-click menu of tab `tab_id`, opened at `position`. Entries
    /// act on that tab, whichever tab is active.
    fn open_tab_menu(&mut self, tab_id: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<usize> = self.tabs.iter().map(|t| t.id).collect();
        let keys = keymap(&cx.global::<AppState>().settings.keybindings);
        let ws = cx.entity().downgrade();
        // A command of the tab's own, run with the tab active.
        let command = |label: &'static str, icon: IconName, id: &'static str| {
            MenuEntry::new(
                label,
                on_workspace(&ws, move |this, window, cx| {
                    this.activate_tab_id(tab_id, window, cx);
                    this.run_command(id, window, cx);
                }),
            )
            .icon(icon)
            .keys(key_for(id, &keys))
        };
        let close = MenuEntry::new(
            "Close",
            on_workspace(&ws, move |this, window, cx| {
                if let Some(i) = this.tab_index(tab_id) {
                    this.request_close_tab(i, window, cx);
                }
            }),
        )
        .icon(IconName::Close)
        .keys(key_for("tab.close", &keys));
        let close_many = |label: &'static str, scope: CloseScope| {
            MenuEntry::new(
                label,
                on_workspace(&ws, move |this, window, cx| this.close_from_menu(tab_id, scope, window, cx)),
            )
            .disabled(scope.select(&ids, tab_id).is_empty())
        };
        let menu = Menu::build(window, cx, |menu| {
            menu.at(position)
                .entry(command("Rename…", IconName::Pencil, "tab.rename"))
                .entry(command("Duplicate", IconName::Copy, "tab.duplicate"))
                .separator()
                .entry(command("Split Right", IconName::Columns2, "pane.split_right"))
                .entry(command("Split Down", IconName::Rows2, "pane.split_down"))
                .separator()
                .entry(close)
                .entry(close_many("Close Other Tabs", CloseScope::Others))
                .entry(close_many("Close Tabs to the Right", CloseScope::ToTheRight))
        });
        self.open_menu(menu, cx);
    }

    /// Closes the tabs `scope` picks around tab `tab_id`, which stays open
    /// and active.
    fn close_from_menu(&mut self, tab_id: usize, scope: CloseScope, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<usize> = self.tabs.iter().map(|t| t.id).collect();
        let doomed = scope.select(&ids, tab_id);
        if doomed.is_empty() {
            return;
        }
        self.activate_tab_id(tab_id, window, cx);
        self.request_close_tabs(doomed, window, cx);
    }

    /// Closes several tabs, asking once when the tab policy asks for all of
    /// them together (see [`Self::request_close_tab`]).
    fn request_close_tabs(&mut self, ids: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let policy = cx.global::<AppState>().settings.safety.confirm_close_tab;
        let work: Vec<Work> =
            self.tabs.iter().filter(|t| ids.contains(&t.id)).map(|t| Work::of(&t.views(), cx)).collect();
        let running = work.iter().filter(|w| w.running).count();
        if !work.into_iter().sum::<Work>().asks(policy) {
            return self.close_tabs(&ids, window, cx);
        }
        let body = format!(
            "{} The recordings stay in your history and can be restored.",
            match running {
                0 => "Their shell sessions will end.".to_owned(),
                1 => "A program is still running in one of them and will be terminated.".to_owned(),
                n => format!("Programs are still running in {n} of them and will be terminated."),
            }
        );
        let title = format!("Close {} tabs?", ids.len());
        self.confirm(title, body, "Close tabs", ConfirmAction::CloseTabs(ids), None, window, cx);
    }

    /// Closes the tabs `ids` without asking. Natively attached tmux windows
    /// are detached, so they keep running in tmux.
    pub(super) fn close_tabs(&mut self, ids: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        for &id in ids {
            // Removes the tab if it shows a native tmux window; no-op otherwise.
            self.native_close(id, false, window, cx);
            if let Some(i) = self.tab_index(id) {
                self.remove_tab(i, window, cx);
            }
        }
    }
}

/// Which tabs a bulk close from a tab's menu affects.
#[derive(Debug, Clone, Copy)]
enum CloseScope {
    /// Every tab but the clicked one.
    Others,
    /// The tabs after the clicked one.
    ToTheRight,
}

impl CloseScope {
    /// Ids picked from `ids` (in strip order) around the tab `target`.
    fn select(self, ids: &[usize], target: usize) -> Vec<usize> {
        let Some(at) = ids.iter().position(|&id| id == target) else { return Vec::new() };
        match self {
            Self::Others => ids.iter().copied().filter(|&id| id != target).collect(),
            Self::ToTheRight => ids[at + 1..].to_vec(),
        }
    }
}

/// A menu callback that runs `f` on the workspace, if it is still open.
fn on_workspace(
    ws: &WeakEntity<Workspace>,
    f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let ws = ws.clone();
    move |window, cx| {
        ws.update(cx, |this, cx| f(this, window, cx)).ok();
    }
}

/// Fill of the title bar and the tab bar, following window transparency.
fn chrome_surface(cx: &App) -> Hsla {
    Surfaces::new(&cx.global::<AppState>().settings.appearance).chrome(cx.theme().ui().sidebar)
}

/// The text a tab shows for `title`. A path has the `home` directory
/// replaced by `~`, and one still longer than [`PATH_LABEL_MAX_CHARS`] keeps
/// only its last components (`…/deep/folder`), the part that tells tabs
/// apart. Other titles are returned unchanged.
fn tab_label(title: &str, home: Option<&str>) -> String {
    if !is_path(title) {
        return title.to_owned();
    }
    let path = home.and_then(|home| replace_home(title, home)).unwrap_or_else(|| title.to_owned());
    path_tail(&path, PATH_LABEL_MAX_CHARS)
}

/// `/…`, `~…`, `\\server\…` or a drive path such as `C:\…`.
fn is_path(s: &str) -> bool {
    let mut chars = s.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(first), ..) if first == '~' || SEPARATORS.contains(&first) => true,
        (Some(drive), Some(':'), next) => drive.is_ascii_alphabetic() && next.is_none_or(|c| SEPARATORS.contains(&c)),
        _ => false,
    }
}

/// `path` with a leading `home` replaced by `~`, matching whole components.
/// A Windows home (with a drive or `\`) matches case-insensitively and with
/// either separator.
fn replace_home(path: &str, home: &str) -> Option<String> {
    let home = home.trim_end_matches(SEPARATORS);
    if home.is_empty() {
        return None;
    }
    let windows = home.contains(['\\', ':']);
    let same = |a: char, b: char| {
        a == b || windows && (a.eq_ignore_ascii_case(&b) || SEPARATORS.contains(&a) && SEPARATORS.contains(&b))
    };
    let (head, rest) = (path.get(..home.len())?, &path[home.len()..]);
    let matches = head.chars().zip(home.chars()).all(|(a, b)| same(a, b));
    (matches && rest.chars().next().is_none_or(|c| SEPARATORS.contains(&c))).then(|| format!("~{rest}"))
}

/// `path` cut to `…` and as many trailing components as fit in `max`
/// characters. The last component is kept whole even when it alone is
/// longer; the tab truncates that end itself.
fn path_tail(path: &str, max: usize) -> String {
    let len = path.chars().count();
    if len <= max {
        return path.to_owned();
    }
    let trimmed = path.trim_end_matches(SEPARATORS);
    let mut tail: Option<&str> = None;
    for (at, _) in trimmed.rmatch_indices(SEPARATORS) {
        let candidate = &trimmed[at..];
        if tail.is_some() && candidate.chars().count() + 1 > max {
            break;
        }
        tail = Some(candidate);
    }
    match tail {
        Some(tail) if tail.chars().count() + 1 < len => format!("…{tail}"),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_titles_are_kept() {
        for title in ["bash", "vim notes.txt", "Windows PowerShell", "user@host: ~/src", ""] {
            assert_eq!(tab_label(title, Some("/home/me")), title);
        }
    }

    #[test]
    fn home_becomes_a_tilde() {
        assert_eq!(tab_label("/home/me/src", Some("/home/me")), "~/src");
        assert_eq!(tab_label("/home/me", Some("/home/me/")), "~");
        assert_eq!(tab_label("/home/meow/src", Some("/home/me")), "/home/meow/src");
        assert_eq!(tab_label("/home/ME/src", Some("/home/me")), "/home/ME/src");
    }

    #[test]
    fn windows_home_ignores_case_and_separator_style() {
        let home = Some(r"C:\Users\me");
        assert_eq!(tab_label(r"C:\Users\Me\projects", home), r"~\projects");
        assert_eq!(tab_label("c:/users/me/projects", home), "~/projects");
        assert_eq!(tab_label(r"D:\Users\me\projects", home), r"D:\Users\me\projects");
    }

    #[test]
    fn long_paths_keep_their_last_components() {
        assert_eq!(
            tab_label("/tmp/rs-long/a-very-long-directory-name/another-quite-long-directory/and-more", None),
            "…/and-more"
        );
        assert_eq!(tab_label(r"C:\Users\me\projects\very\deep\folder", None), r"…\very\deep\folder");
        assert_eq!(tab_label(r"C:\Users\me\projects\very\deep\folder", Some(r"C:\Users\me")), r"…\very\deep\folder");
        assert_eq!(tab_label("~/src/redshell/crates/redshell-app/src/", None), "…/redshell-app/src");
    }

    #[test]
    fn an_overlong_last_component_is_kept_whole() {
        assert_eq!(tab_label("/srv/an-extremely-long-directory-name", None), "…/an-extremely-long-directory-name");
        assert_eq!(tab_label("/an-extremely-long-directory-name", None), "/an-extremely-long-directory-name");
        assert_eq!(tab_label(r"C:\an-extremely-long-directory-name", None), r"…\an-extremely-long-directory-name");
    }

    #[test]
    fn close_others_keeps_only_the_clicked_tab() {
        assert_eq!(CloseScope::Others.select(&[4, 7, 2, 9], 2), [4, 7, 9]);
        assert!(CloseScope::Others.select(&[4], 4).is_empty());
    }

    #[test]
    fn close_to_the_right_takes_the_later_tabs() {
        assert_eq!(CloseScope::ToTheRight.select(&[4, 7, 2, 9], 7), [2, 9]);
        assert!(CloseScope::ToTheRight.select(&[4, 7, 2, 9], 9).is_empty());
    }

    #[test]
    fn a_closed_tab_selects_nothing() {
        assert!(CloseScope::Others.select(&[4, 7], 5).is_empty());
        assert!(CloseScope::ToTheRight.select(&[4, 7], 5).is_empty());
    }

    #[test]
    fn recognises_paths() {
        assert!(is_path("/") && is_path("~") && is_path(r"\\server\share") && is_path("C:") && is_path("d:/x"));
        assert!(!is_path("bash") && !is_path("C:x") && !is_path("1:/x") && !is_path(""));
    }
}
