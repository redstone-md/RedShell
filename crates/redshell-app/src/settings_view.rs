//! Settings panel. Every control writes through [`update_settings`], which
//! saves `config.toml` and re-applies the change live.

use gpui::prelude::*;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString, Window, div, px,
};
use redshell_core::settings::{
    ConfirmPolicy, CursorStyle, MultiplexerKind, Settings, TabBarPosition, WindowBackground,
};
use redshell_theme::Theme;
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, Modal, Segmented, Stepper, Switch, ThemeExt, alpha, section_label, setting_row,
};

use crate::state::{AppState, update_settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
    EditFile,
    ImportTheme,
    RevealConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Appearance,
    Terminal,
    Safety,
    Sessions,
}

pub struct SettingsView {
    focus: FocusHandle,
    tab: Tab,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn opts<const N: usize>(items: [(&'static str, &'static str); N]) -> Vec<(SharedString, SharedString)> {
    items.into_iter().map(|(v, l)| (v.into(), l.into())).collect()
}

fn policy_str(p: ConfirmPolicy) -> &'static str {
    match p {
        ConfirmPolicy::Always => "always",
        ConfirmPolicy::Running => "running",
        ConfirmPolicy::Never => "never",
    }
}

fn parse_policy(s: &str) -> ConfirmPolicy {
    match s {
        "running" => ConfirmPolicy::Running,
        "never" => ConfirmPolicy::Never,
        _ => ConfirmPolicy::Always,
    }
}

/// A switch bound to one boolean setting.
fn toggle(id: &'static str, value: bool, set: fn(&mut Settings, bool)) -> Switch {
    Switch::new(id, value).on_toggle(move |on, _w, cx| update_settings(cx, |s| set(s, on)))
}

/// A stepper bound to one numeric setting.
fn stepper(id: &'static str, label: String, apply: fn(&mut Settings, i32)) -> Stepper {
    Stepper::new(id, label).on_step(move |d, _w, cx| update_settings(cx, |s| apply(s, d)))
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { focus, tab: Tab::Appearance }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(SettingsEvent::Close);
            cx.stop_propagation();
        }
    }

    fn theme_card(theme: &Theme, active: bool, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let p = theme.ui;
        let id = theme.id.clone();
        let swatch = |c: redshell_theme::Rgba| {
            div().size(px(14.)).rounded_full().border_1().border_color(alpha(p.foreground, 0.15)).bg(c)
        };
        let ansi = theme.terminal.ansi();
        div()
            .id(SharedString::from(format!("theme-{}", theme.id)))
            .flex()
            .flex_col()
            .w(px(168.))
            .rounded(t.radius_lg())
            .border_2()
            .border_color(if active { ui.ring } else { ui.border })
            .overflow_hidden()
            .cursor_pointer()
            .hover(|s| s.shadow_md())
            .on_click(move |_, _w, cx| {
                let id = id.clone();
                update_settings(cx, |s| s.appearance.theme = id);
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .h(px(74.))
                    .p(px(10.))
                    .bg(theme.terminal.background)
                    .font_family(t.mono_font.clone())
                    .text_size(px(11.))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(div().text_color(ansi[2]).child("➜"))
                            .child(div().text_color(ansi[4]).child("~/src"))
                            .child(div().text_color(theme.terminal.foreground).child("cargo run")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(3.))
                            .children(ansi[1..7].iter().map(|c| div().w(px(14.)).h(px(6.)).rounded(px(2.)).bg(*c))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.))
                    .py(px(7.))
                    .bg(p.card)
                    .text_color(p.card_foreground)
                    .text_size(px(12.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(theme.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(3.))
                            .child(swatch(p.primary))
                            .child(swatch(p.accent))
                            .child(swatch(p.background)),
                    ),
            )
    }

    fn appearance(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = &cx.global::<AppState>().settings;
        let a = s.appearance.clone();
        let themes: Vec<Theme> = cx.global::<AppState>().themes.iter().cloned().collect();
        let active = cx.theme().theme.id.clone();
        let mut out = vec![
            section_label("Theme", cx).into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.))
                .children(themes.iter().map(|th| Self::theme_card(th, th.id == active, cx)))
                .into_any_element(),
            div()
                .flex()
                .gap(px(8.))
                .pt(px(10.))
                .child(
                    Button::new("import-theme")
                        .label("Import tweakcn theme from clipboard")
                        .icon("⎘")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ImportTheme))),
                )
                .child(
                    Button::new("reveal-themes")
                        .label("Open config folder")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RevealConfig))),
                )
                .into_any_element(),
            section_label("Typography", cx).into_any_element(),
        ];
        out.push(setting_row(
            "Font size",
            Some(&format!("Terminal font: {}", a.font_family)),
            stepper("font-size", format!("{:.0}", a.font_size), |s, d| s.appearance.font_size += d as f32),
            cx,
        ));
        out.push(setting_row(
            "Line height",
            None,
            stepper("line-height", format!("{:.2}", a.line_height), |s, d| s.appearance.line_height += d as f32 * 0.05),
            cx,
        ));
        out.push(setting_row(
            "UI font size",
            None,
            stepper("ui-size", format!("{:.0}", a.ui_font_size), |s, d| s.appearance.ui_font_size += d as f32),
            cx,
        ));
        out.push(section_label("Window", cx).into_any_element());
        out.push(setting_row(
            "Background opacity",
            Some("Terminal background; combine with a transparent or blurred window"),
            stepper("opacity", format!("{:.0}%", a.background_opacity * 100.0), |s, d| {
                s.appearance.background_opacity += d as f32 * 0.05
            }),
            cx,
        ));
        out.push(setting_row(
            "Window background",
            None,
            Segmented::new(
                "window-bg",
                opts([("opaque", "Opaque"), ("transparent", "Transparent"), ("blurred", "Blurred")]),
                match a.window_background {
                    WindowBackground::Opaque => "opaque",
                    WindowBackground::Transparent => "transparent",
                    WindowBackground::Blurred => "blurred",
                },
            )
            .on_select(|v, _w, cx| {
                update_settings(cx, |s| {
                    s.appearance.window_background = match v.as_ref() {
                        "transparent" => WindowBackground::Transparent,
                        "blurred" => WindowBackground::Blurred,
                        _ => WindowBackground::Opaque,
                    }
                })
            }),
            cx,
        ));
        out.push(setting_row(
            "Background image opacity",
            Some(
                &a.background_image
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Set appearance.background_image in config.toml".into()),
            ),
            stepper("img-opacity", format!("{:.0}%", a.background_image_opacity * 100.0), |s, d| {
                s.appearance.background_image_opacity += d as f32 * 0.05
            }),
            cx,
        ));
        out.push(setting_row(
            "Padding",
            None,
            stepper("padding", format!("{:.0}px", a.padding), |s, d| s.appearance.padding += d as f32 * 2.0),
            cx,
        ));
        out.push(setting_row(
            "Tab bar",
            None,
            Segmented::new(
                "tab-bar",
                opts([("top", "Top"), ("bottom", "Bottom"), ("hidden", "Hidden")]),
                match a.tab_bar {
                    TabBarPosition::Top => "top",
                    TabBarPosition::Bottom => "bottom",
                    TabBarPosition::Hidden => "hidden",
                },
            )
            .on_select(|v, _w, cx| {
                update_settings(cx, |s| {
                    s.appearance.tab_bar = match v.as_ref() {
                        "bottom" => TabBarPosition::Bottom,
                        "hidden" => TabBarPosition::Hidden,
                        _ => TabBarPosition::Top,
                    }
                })
            }),
            cx,
        ));
        out.push(setting_row(
            "Sidebar",
            None,
            toggle("sidebar", a.show_sidebar, |s, v| s.appearance.show_sidebar = v),
            cx,
        ));
        out.push(setting_row(
            "Status bar",
            None,
            toggle("statusbar", a.show_status_bar, |s, v| s.appearance.show_status_bar = v),
            cx,
        ));
        out
    }

    fn terminal(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = cx.global::<AppState>().settings.clone();
        let a = &s.appearance;
        vec![
            section_label("Cursor", cx).into_any_element(),
            setting_row(
                "Cursor style",
                None,
                Segmented::new(
                    "cursor",
                    opts([("block", "Block"), ("bar", "Bar"), ("underline", "Underline"), ("hollow", "Hollow")]),
                    match a.cursor_style {
                        CursorStyle::Block => "block",
                        CursorStyle::Bar => "bar",
                        CursorStyle::Underline => "underline",
                        CursorStyle::Hollow => "hollow",
                    },
                )
                .on_select(|v, _w, cx| {
                    update_settings(cx, |s| {
                        s.appearance.cursor_style = match v.as_ref() {
                            "bar" => CursorStyle::Bar,
                            "underline" => CursorStyle::Underline,
                            "hollow" => CursorStyle::Hollow,
                            _ => CursorStyle::Block,
                        }
                    })
                }),
                cx,
            ),
            setting_row(
                "Blinking cursor",
                None,
                toggle("blink", a.cursor_blink, |s, v| s.appearance.cursor_blink = v),
                cx,
            ),
            section_label("Behaviour", cx).into_any_element(),
            setting_row(
                "Copy on select",
                Some("Selected text goes to the clipboard immediately"),
                toggle("copy-select", s.terminal.copy_on_select, |s, v| s.terminal.copy_on_select = v),
                cx,
            ),
            setting_row(
                "Visual bell",
                None,
                toggle("bell", s.terminal.visual_bell, |s, v| s.terminal.visual_bell = v),
                cx,
            ),
            setting_row(
                "Bold text uses bright colours",
                None,
                toggle("bold-bright", a.bold_is_bright, |s, v| s.appearance.bold_is_bright = v),
                cx,
            ),
            setting_row(
                "Scrollback",
                Some("Lines kept in memory per pane (history on disk is unlimited)"),
                stepper("scrollback", format!("{}k", s.terminal.scrollback_lines / 1000), |s, d| {
                    s.terminal.scrollback_lines =
                        (s.terminal.scrollback_lines as i64 + d as i64 * 5000).max(1000) as usize
                }),
                cx,
            ),
            setting_row(
                "Shell",
                Some(&s.terminal.shell.clone().unwrap_or_else(redshell_core::shell::default_shell)),
                div()
                    .text_size(cx.theme().text_xs())
                    .text_color(cx.theme().ui().muted_foreground)
                    .child("terminal.shell"),
                cx,
            ),
        ]
    }

    fn safety(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = cx.global::<AppState>().settings.safety.clone();
        let policy = |id: &'static str, v: ConfirmPolicy, set: fn(&mut Settings, ConfirmPolicy)| {
            Segmented::new(
                id,
                opts([("always", "Always"), ("running", "If running"), ("never", "Never")]),
                policy_str(v),
            )
            .on_select(move |v, _w, cx| update_settings(cx, |s| set(s, parse_policy(&v))))
        };
        vec![
            section_label("Confirm before closing", cx).into_any_element(),
            setting_row(
                "Closing a tab",
                Some("Enter/Esc cancel; confirming needs a click or Ctrl+Enter"),
                policy("p-tab", s.confirm_close_tab, |s, p| s.safety.confirm_close_tab = p),
                cx,
            ),
            setting_row(
                "Closing a window",
                None,
                policy("p-win", s.confirm_close_window, |s, p| s.safety.confirm_close_window = p),
                cx,
            ),
            setting_row(
                "Quitting RedShell",
                None,
                policy("p-quit", s.confirm_quit, |s, p| s.safety.confirm_quit = p),
                cx,
            ),
            setting_row(
                "Require typing “close” to quit",
                Some("An extra speed bump for windows full of long-running sessions"),
                Switch::new("typed", s.typed_confirmation.is_some()).on_toggle(|on, _w, cx| {
                    update_settings(cx, |s| s.safety.typed_confirmation = on.then(|| "close".into()))
                }),
                cx,
            ),
            setting_row(
                "Confirm multi-line paste",
                Some("Only when the shell has no bracketed-paste protection"),
                toggle("ml-paste", s.confirm_multiline_paste, |s, v| s.safety.confirm_multiline_paste = v),
                cx,
            ),
        ]
    }

    fn sessions(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = cx.global::<AppState>().settings.clone();
        vec![
            section_label("History", cx).into_any_element(),
            setting_row(
                "Record sessions",
                Some("Every byte, searchable. Applies to new tabs after restart."),
                toggle("hist", s.history.enabled, |s, v| s.history.enabled = v),
                cx,
            ),
            setting_row(
                "Restore tabs on start",
                None,
                toggle("restore", s.history.restore_tabs, |s, v| s.history.restore_tabs = v),
                cx,
            ),
            setting_row(
                "Replay scrollback into restored tabs",
                None,
                toggle("replay", s.history.restore_scrollback, |s, v| s.history.restore_scrollback = v),
                cx,
            ),
            setting_row(
                "Keep history for",
                Some("0 = forever. Pinned and open sessions are never pruned."),
                stepper(
                    "retain",
                    if s.history.retain_days == 0 { "∞".into() } else { format!("{}d", s.history.retain_days) },
                    |s, d| s.history.retain_days = (s.history.retain_days as i64 + d as i64 * 7).max(0) as u32,
                ),
                cx,
            ),
            section_label("Multiplexer", cx).into_any_element(),
            setting_row(
                "Preferred multiplexer",
                Some("Used locally, over SSH and through WSL on Windows"),
                Segmented::new(
                    "mux",
                    opts([("tmux", "tmux"), ("screen", "screen")]),
                    match s.multiplexer.preferred {
                        MultiplexerKind::Tmux => "tmux",
                        MultiplexerKind::Screen => "screen",
                    },
                )
                .on_select(|v, _w, cx| {
                    update_settings(cx, |s| {
                        s.multiplexer.preferred =
                            if v.as_ref() == "screen" { MultiplexerKind::Screen } else { MultiplexerKind::Tmux }
                    })
                }),
                cx,
            ),
            setting_row(
                "Run new local tabs inside the multiplexer",
                Some("Tabs then survive crashes and restarts and re-attach automatically"),
                toggle("auto-mux", s.multiplexer.auto_attach_local, |s, v| s.multiplexer.auto_attach_local = v),
                cx,
            ),
        ]
    }
}

impl Render for SettingsView {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let body = match self.tab {
            Tab::Appearance => self.appearance(cx),
            Tab::Terminal => self.terminal(cx),
            Tab::Safety => self.safety(cx),
            Tab::Sessions => self.sessions(cx),
        };
        let nav = [
            (Tab::Appearance, "Appearance", "◐"),
            (Tab::Terminal, "Terminal", "›"),
            (Tab::Safety, "Safety", "⛨"),
            (Tab::Sessions, "Sessions", "≡"),
        ];
        let problems = cx.global::<AppState>().problems.clone();
        let this = cx.entity().downgrade();
        let close = this.clone();
        Modal::new("settings")
            .width(px(900.))
            .on_backdrop_click(move |_, cx| {
                close.update(cx, |_, cx| cx.emit(SettingsEvent::Close)).ok();
            })
            .child(
                div()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .h(px(600.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .w(px(190.))
                            .p(px(12.))
                            .border_r_1()
                            .border_color(ui.border)
                            .bg(ui.sidebar)
                            .child(
                                div()
                                    .px(px(10.))
                                    .pb(px(10.))
                                    .text_size(t.ui_size + px(2.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Settings"),
                            )
                            .children(nav.into_iter().map(|(tab, label, glyph)| {
                                let active = tab == self.tab;
                                Button::new(label)
                                    .label(label)
                                    .icon(glyph)
                                    .variant(ButtonVariant::Ghost)
                                    .selected(active)
                                    .full_width()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tab = tab;
                                        cx.notify();
                                    }))
                            }))
                            .child(div().flex_1())
                            .child(
                                Button::new("edit-file")
                                    .label("Edit config.toml")
                                    .icon("✎")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .full_width()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::EditFile))),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-body")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(24.))
                            .pb(px(24.))
                            .children(problems.into_iter().map(|p| {
                                div()
                                    .mt(px(12.))
                                    .p(px(10.))
                                    .rounded(t.radius_md())
                                    .bg(alpha(ui.destructive, 0.12))
                                    .text_color(ui.destructive)
                                    .text_size(t.text_sm())
                                    .child(SharedString::from(p))
                            }))
                            .children(body),
                    ),
            )
    }
}
