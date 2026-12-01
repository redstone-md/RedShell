//! Settings panel. Every control writes through [`update_settings`], which
//! saves `config.toml` and re-applies the change live.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    PathPromptOptions, SharedString, Subscription, Window, div, px,
};
use redshell_core::settings::{
    ConfirmPolicy, CursorStyle, ImageFit, MultiplexerKind, Settings, SidebarSection, TabBarPosition, WindowBackground,
};
use redshell_core::{LaunchKind, LaunchProfile};
use redshell_theme::Theme;
use redshell_ui::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, IconName, Kbd, Modal, Segmented, Select, SelectOption,
    Stepper, Switch, ThemeExt, alpha, section_label, setting_row,
};

use crate::commands::{COMMANDS, key_for, keymap};
use crate::picker::{Picker, PickerEvent, PickerItem, PickerKind};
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
    Keys,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Appearance => "Appearance",
            Tab::Terminal => "Terminal",
            Tab::Safety => "Safety",
            Tab::Sessions => "Sessions",
            Tab::Keys => "Keybindings",
        }
    }
}

/// Which font setting the font picker edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontTarget {
    Terminal,
    Ui,
}

pub struct SettingsView {
    focus: FocusHandle,
    tab: Tab,
    font_picker: Option<(FontTarget, Entity<Picker>, Subscription)>,
    /// The section whose reset button was clicked once (a second click resets).
    reset_armed: Option<Tab>,
}

/// Whether a font family name looks monospaced (used to list likely
/// terminal fonts first; any font can still be picked).
pub fn looks_monospace(name: &str) -> bool {
    const HINTS: &[&str] = &[
        "mono",
        "code",
        "consol",
        "courier",
        "menlo",
        "monaco",
        "fixed",
        "terminal",
        "term",
        "hack",
        "iosevka",
        "inconsolata",
        "typewriter",
        "nerd font",
        "jetbrains",
        "cascadia",
        "fira",
        "hasklig",
        "victor",
        "plex mono",
    ];
    let lower = name.to_lowercase();
    HINTS.iter().any(|h| lower.contains(h))
}

/// De-duplicated, sorted font names; with `mono_first`, likely monospaced
/// fonts come first. Returns (name, looks monospaced).
pub fn font_choices(mut names: Vec<String>, mono_first: bool) -> Vec<(String, bool)> {
    names.retain(|n| !n.trim().is_empty() && !n.starts_with('.'));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let mut out: Vec<(String, bool)> = names.into_iter().map(|n| (n.clone(), looks_monospace(&n))).collect();
    if mono_first {
        out.sort_by_key(|(_, mono)| !*mono);
    }
    out
}

/// Choices for the Shell setting: the system default, then every local
/// shell profile (the configured shell leads that list even when it is not
/// on `PATH`). Values are programs; the system default is `""`.
pub fn shell_options<'a>(profiles: impl IntoIterator<Item = &'a LaunchProfile>) -> Vec<SelectOption> {
    let system = redshell_core::shell::default_shell();
    let system_name = std::path::Path::new(&system).file_stem().map_or(system.clone(), |s| s.to_string_lossy().into());
    let mut out = vec![SelectOption::new("", format!("System default ({system_name})"))];
    for p in profiles.into_iter().filter(|p| p.kind == LaunchKind::Shell) {
        let program = p.command.program.clone();
        if !out.iter().any(|o| o.value.as_ref() == program) {
            out.push(SelectOption::new(program.clone(), p.name.clone()).detail(program));
        }
    }
    out
}

/// Font weights offered in Settings, by name.
const FONT_WEIGHTS: [(u16, &str); 9] = [
    (100, "Thin"),
    (200, "Extra light"),
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "Semibold"),
    (700, "Bold"),
    (800, "Extra bold"),
    (900, "Black"),
];

/// Restores the defaults of the settings a tab shows (and only those: e.g.
/// the theme and the shell are kept).
pub fn reset_section(settings: &mut Settings, section: &str) {
    let d = Settings::default();
    let (a, da) = (&mut settings.appearance, &d.appearance);
    match section {
        "Appearance" => {
            a.font_family = da.font_family.clone();
            a.font_size = da.font_size;
            a.line_height = da.line_height;
            a.ui_font_family = da.ui_font_family.clone();
            a.ui_font_size = da.ui_font_size;
            a.background_opacity = da.background_opacity;
            a.window_background = da.window_background;
            a.background_image = da.background_image.clone();
            a.background_image_opacity = da.background_image_opacity;
            a.background_image_fit = da.background_image_fit;
            a.padding = da.padding;
            a.tab_bar = da.tab_bar;
            a.show_sidebar = da.show_sidebar;
            a.sidebar_width = da.sidebar_width;
            a.sidebar_sections = da.sidebar_sections.clone();
            a.show_status_bar = da.show_status_bar;
        }
        "Terminal" => {
            a.cursor_style = da.cursor_style;
            a.cursor_blink = da.cursor_blink;
            a.bold_is_bright = da.bold_is_bright;
            settings.terminal.copy_on_select = d.terminal.copy_on_select;
            settings.terminal.visual_bell = d.terminal.visual_bell;
            settings.terminal.scrollback_lines = d.terminal.scrollback_lines;
        }
        "Safety" => {
            settings.safety = d.safety;
            settings.updates = d.updates;
        }
        "Sessions" => {
            let h = &mut settings.history;
            h.enabled = d.history.enabled;
            h.restore_tabs = d.history.restore_tabs;
            h.restore_scrollback = d.history.restore_scrollback;
            h.retain_days = d.history.retain_days;
            settings.multiplexer.preferred = d.multiplexer.preferred;
            settings.multiplexer.auto_attach_local = d.multiplexer.auto_attach_local;
        }
        "Keybindings" => settings.keybindings.clear(),
        _ => {}
    }
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.font_picker {
            Some((_, picker, _)) => picker.focus_handle(cx),
            None => self.focus.clone(),
        }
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
fn stepper(id: &'static str, label: String, unit: &'static str, apply: fn(&mut Settings, i32)) -> Stepper {
    Stepper::new(id, label).unit(unit).on_step(move |d, _w, cx| update_settings(cx, |s| apply(s, d)))
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { focus, tab: Tab::Appearance, font_picker: None, reset_armed: None }
    }

    fn open_font_picker(&mut self, target: FontTarget, window: &mut Window, cx: &mut Context<Self>) {
        let a = &cx.global::<AppState>().settings.appearance;
        let current = match target {
            FontTarget::Terminal => a.font_family.clone(),
            FontTarget::Ui => a.ui_font_family.clone(),
        };
        let mut names = window.text_system().all_font_names();
        names.push(current.clone());
        let items: Vec<PickerItem> = font_choices(names, target == FontTarget::Terminal)
            .into_iter()
            .map(|(name, mono)| PickerItem {
                icon: Some(if mono { IconName::Terminal } else { IconName::Type }),
                subtitle: if mono { "monospace".into() } else { String::new() },
                keywords: if mono { "mono".into() } else { String::new() },
                title: name.clone(),
                id: name,
                ..Default::default()
            })
            .collect();
        let title = match target {
            FontTarget::Terminal => "Terminal font (monospaced fonts first)",
            FontTarget::Ui => "Interface font",
        };
        let picker = cx.new(|cx| {
            let mut p = Picker::new(PickerKind::Fonts, title, "Search installed fonts…", items, window, cx);
            p.select_id(&current);
            p
        });
        let sub = cx.subscribe_in(&picker, window, move |this, _, ev: &PickerEvent, window, cx| match ev {
            PickerEvent::Confirmed { id, .. } => {
                let id = id.clone();
                update_settings(cx, |s| match target {
                    FontTarget::Terminal => s.appearance.font_family = id,
                    FontTarget::Ui => s.appearance.ui_font_family = id,
                });
                this.close_font_picker(window, cx);
            }
            PickerEvent::Dismissed { .. } => this.close_font_picker(window, cx),
            _ => {}
        });
        self.font_picker = Some((target, picker, sub));
        cx.notify();
    }

    fn close_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.font_picker = None;
        self.focus.focus(window);
        cx.notify();
    }

    fn choose_background_image(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as background".into()),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                cx.update(|cx| update_settings(cx, |s| s.appearance.background_image = Some(path))).ok();
            }
        })
        .detach();
    }

    /// "Reset <section> to defaults", armed by the first click.
    fn reset_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.tab;
        let armed = self.reset_armed == Some(tab);
        div()
            .flex()
            .justify_end()
            .pt(px(16.))
            .child(
                Button::new("reset-section")
                    .label(if armed {
                        format!("Click again to reset {}", tab.label())
                    } else {
                        format!("Reset {} to defaults", tab.label())
                    })
                    .icon(IconName::Reset)
                    .size(ButtonSize::Sm)
                    .variant(if armed { ButtonVariant::Destructive } else { ButtonVariant::Ghost })
                    .tooltip(match tab {
                        Tab::Appearance => "Fonts, window and layout; the theme is kept",
                        Tab::Keys => "Removes every [keybindings] override",
                        _ => "Only the settings on this page",
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.reset_armed == Some(tab) {
                            this.reset_armed = None;
                            update_settings(cx, |s| reset_section(s, tab.label()));
                        } else {
                            this.reset_armed = Some(tab);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn font_button(id: &'static str, name: &str, target: FontTarget, cx: &mut Context<Self>) -> Button {
        Button::new(id)
            .label(name.to_owned())
            .icon(IconName::Type)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Sm)
            .tooltip("Choose from installed fonts")
            .on_click(cx.listener(move |this, _, window, cx| this.open_font_picker(target, window, cx)))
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
            .w(px(154.))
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
                    )
                    // UI palette swatches, out of the way of the name.
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(3.))
                            .child(swatch(p.primary))
                            .child(swatch(p.accent))
                            .child(swatch(p.background)),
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
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(theme.name.clone()),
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
                        .icon(IconName::ClipboardPaste)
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
            "Terminal font",
            Some("Monospaced fonts are listed first"),
            Self::font_button("font-family", &a.font_family, FontTarget::Terminal, cx),
            cx,
        ));
        out.push(setting_row(
            "Font size",
            None,
            stepper("font-size", format!("{:.0}", a.font_size), "px", |s, d| s.appearance.font_size += d as f32),
            cx,
        ));
        out.push(setting_row(
            "Line height",
            Some("Multiple of the font size"),
            stepper("line-height", format!("{:.2}", a.line_height), "×", |s, d| {
                s.appearance.line_height += d as f32 * 0.05
            }),
            cx,
        ));
        out.push(setting_row(
            "Interface font",
            None,
            Self::font_button("ui-font-family", &a.ui_font_family, FontTarget::Ui, cx),
            cx,
        ));
        out.push(setting_row(
            "Interface font size",
            None,
            stepper("ui-size", format!("{:.0}", a.ui_font_size), "px", |s, d| s.appearance.ui_font_size += d as f32),
            cx,
        ));
        out.push(section_label("Window", cx).into_any_element());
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
        if a.window_background != WindowBackground::Opaque {
            out.push(setting_row(
                "Background opacity",
                Some("Lower values let more of the desktop show through"),
                stepper("opacity", format!("{:.0}", a.background_opacity * 100.0), "%", |s, d| {
                    s.appearance.background_opacity += d as f32 * 0.05
                }),
                cx,
            ));
        }
        let has_image = a.background_image.is_some();
        out.push(setting_row(
            "Background image",
            Some(
                &a.background_image
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Shown behind the terminal text in every pane".into()),
            ),
            div()
                .flex()
                .gap(px(6.))
                .child(
                    Button::new("bg-choose")
                        .label(if has_image { "Change…" } else { "Choose…" })
                        .icon(IconName::FolderOpen)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_background_image(cx))),
                )
                .when(has_image, |d| {
                    d.child(
                        Button::new("bg-remove")
                            .label("Remove")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .on_click(|_, _, cx| update_settings(cx, |s| s.appearance.background_image = None)),
                    )
                }),
            cx,
        ));
        if has_image {
            out.push(setting_row(
                "Image opacity",
                None,
                stepper("img-opacity", format!("{:.0}", a.background_image_opacity * 100.0), "%", |s, d| {
                    s.appearance.background_image_opacity += d as f32 * 0.05
                }),
                cx,
            ));
            out.push(setting_row(
                "Image fit",
                None,
                Segmented::new(
                    "img-fit",
                    opts([("cover", "Cover"), ("contain", "Contain"), ("fill", "Fill"), ("none", "Original")]),
                    match a.background_image_fit {
                        ImageFit::Cover => "cover",
                        ImageFit::Contain => "contain",
                        ImageFit::Fill => "fill",
                        ImageFit::None => "none",
                    },
                )
                .on_select(|v, _w, cx| {
                    update_settings(cx, |s| {
                        s.appearance.background_image_fit = match v.as_ref() {
                            "contain" => ImageFit::Contain,
                            "fill" => ImageFit::Fill,
                            "none" => ImageFit::None,
                            _ => ImageFit::Cover,
                        }
                    })
                }),
                cx,
            ));
        }
        out.push(setting_row(
            "Padding",
            None,
            stepper("padding", format!("{:.0}", a.padding), "px", |s, d| s.appearance.padding += d as f32 * 2.0),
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
            "Status bar",
            None,
            toggle("statusbar", a.show_status_bar, |s, v| s.appearance.show_status_bar = v),
            cx,
        ));
        out.push(section_label("Sidebar", cx).into_any_element());
        out.push(setting_row(
            "Show sidebar",
            None,
            toggle("sidebar", a.show_sidebar, |s, v| s.appearance.show_sidebar = v),
            cx,
        ));
        for (i, section) in SidebarSection::ALL.into_iter().enumerate() {
            let description = match section {
                SidebarSection::Multiplexer => Some("tmux or screen sessions on this computer"),
                SidebarSection::Recent => Some("Closed sessions from history"),
                _ => None,
            };
            let switch = Switch::new(("sidebar-section", i), a.sidebar_sections.contains(&section))
                .on_toggle(move |on, _w, cx| update_settings(cx, |s| s.appearance.set_sidebar_section(section, on)));
            out.push(setting_row(section.label(), description, switch, cx));
        }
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
                stepper("scrollback", format!("{}k", s.terminal.scrollback_lines / 1000), "lines", |s, d| {
                    s.terminal.scrollback_lines =
                        (s.terminal.scrollback_lines as i64 + d as i64 * 5000).max(1000) as usize
                }),
                cx,
            ),
            setting_row(
                "Shell",
                Some("Used for new tabs"),
                Select::new(
                    "shell",
                    shell_options(cx.global::<AppState>().all_profiles()),
                    s.terminal.shell.clone().unwrap_or_default(),
                )
                .on_select(|program, _w, cx| {
                    update_settings(cx, |s| {
                        let shell = (!program.is_empty()).then(|| program.to_string());
                        // Arguments belong to the shell they were written for.
                        if s.terminal.shell != shell {
                            s.terminal.shell = shell;
                            s.terminal.shell_args.clear();
                        }
                    })
                }),
                cx,
            ),
        ]
    }

    fn safety(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = cx.global::<AppState>().settings.safety.clone();
        let check_updates = cx.global::<AppState>().settings.updates.check;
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
            section_label("Updates", cx).into_any_element(),
            setting_row(
                "Check for updates",
                Some("Asks GitHub once a day. Nothing is downloaded or installed."),
                toggle("updates", check_updates, |s, v| s.updates.check = v),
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
                    if s.history.retain_days == 0 { "∞".into() } else { format!("{}", s.history.retain_days) },
                    "days",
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

impl SettingsView {
    fn keybindings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let overrides = cx.global::<AppState>().settings.keybindings.clone();
        let keys = keymap(&overrides);
        let t = cx.theme().clone();
        let ui = *t.ui();
        let mut out = vec![
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .pt(px(14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(t.text_xs())
                        .text_color(ui.muted_foreground)
                        .child("Rebind keys under [keybindings] in config.toml, e.g. \"ctrl-shift-x\" = \"tab.new\". An empty command removes a default binding."),
                )
                .child(
                    Button::new("keys-edit")
                        .label("Edit in config.toml")
                        .icon(IconName::Pencil)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::EditFile))),
                )
                .into_any_element(),
        ];
        // Group by category, in order of first appearance.
        let mut categories: Vec<&str> = Vec::new();
        for c in COMMANDS {
            if !categories.contains(&c.category) {
                categories.push(c.category);
            }
        }
        for category in categories {
            out.push(section_label(category, cx).into_any_element());
            for c in COMMANDS.iter().filter(|c| c.category == category) {
                let key = key_for(c.id, &keys);
                let custom = key.as_ref().is_some_and(|k| overrides.contains_key(k));
                out.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .py(px(5.))
                        .border_b_1()
                        .border_color(alpha(ui.border, 0.6))
                        .text_size(t.text_sm())
                        .child(div().flex_1().min_w_0().whitespace_nowrap().text_ellipsis().child(c.title))
                        .child(div().flex_none().text_size(t.text_xs()).text_color(ui.muted_foreground).child(c.id))
                        .when(custom, |d| d.child(Badge::new("custom").variant(BadgeVariant::Primary)))
                        .child(match key {
                            Some(k) => Kbd::new(k).into_any_element(),
                            None => div().text_color(ui.muted_foreground).child("—").into_any_element(),
                        })
                        .into_any_element(),
                );
            }
        }
        out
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
            Tab::Keys => self.keybindings(cx),
        };
        let reset = self.reset_button(cx);
        let nav = [
            (Tab::Appearance, "Appearance", IconName::Palette),
            (Tab::Terminal, "Terminal", IconName::Terminal),
            (Tab::Safety, "Safety", IconName::Shield),
            (Tab::Sessions, "Sessions", IconName::History),
            (Tab::Keys, "Keybindings", IconName::Keyboard),
        ];
        let problems = cx.global::<AppState>().problems.clone();
        let this = cx.entity().downgrade();
        let close = this.clone();
        let modal = Modal::new("settings")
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
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .w(px(190.))
                            .flex_none()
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
                            .children(nav.into_iter().map(|(tab, label, icon)| {
                                let active = tab == self.tab;
                                Button::new(label)
                                    .label(label)
                                    .icon(icon)
                                    .variant(ButtonVariant::Ghost)
                                    .selected(active)
                                    .full_width()
                                    .align_start()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tab = tab;
                                        this.reset_armed = None;
                                        cx.notify();
                                    }))
                            }))
                            .child(div().flex_1())
                            .child(
                                Button::new("edit-file")
                                    .label("Edit config.toml")
                                    .icon(IconName::Pencil)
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
                            .min_w_0()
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
                            .children(body)
                            .child(reset),
                    ),
            );
        // The font picker opens on top of the settings card.
        div().absolute().inset_0().child(modal).children(self.font_picker.as_ref().map(|(_, p, _)| p.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monospace_names_are_detected() {
        for name in ["JetBrains Mono", "Fira Code", "DejaVu Sans Mono", "Cascadia Code", "Iosevka Term", "Menlo"] {
            assert!(looks_monospace(name), "{name}");
        }
        for name in ["DejaVu Sans", "Inter", "Noto Serif", "Helvetica Neue"] {
            assert!(!looks_monospace(name), "{name}");
        }
    }

    #[test]
    fn font_choices_sort_dedup_and_put_mono_first() {
        let names = ["Inter", "Fira Code", "inter", "Arial", "Fira Code", ".Hidden", "DejaVu Sans Mono", ""]
            .map(String::from)
            .to_vec();
        let mono: Vec<_> = font_choices(names.clone(), true).into_iter().map(|(n, _)| n).collect();
        assert_eq!(mono, ["DejaVu Sans Mono", "Fira Code", "Arial", "Inter", "inter"]);
        let plain: Vec<_> = font_choices(names, false).into_iter().map(|(n, _)| n).collect();
        assert_eq!(plain, ["Arial", "DejaVu Sans Mono", "Fira Code", "Inter", "inter"]);
    }

    #[test]
    fn shell_options_list_the_default_then_each_shell_once() {
        use redshell_core::settings::TerminalSettings;
        use redshell_core::shell::local_shell_profile;
        let shell = |program: &str| {
            local_shell_profile(&TerminalSettings { shell: Some(program.into()), ..Default::default() })
        };
        let mut agent = shell("/usr/bin/claude");
        agent.kind = LaunchKind::Agent;
        let profiles = [shell("/opt/custom/zsh"), shell("/bin/bash"), shell("/opt/custom/zsh"), agent];
        let options = shell_options(&profiles);
        let values: Vec<&str> = options.iter().map(|o| o.value.as_ref()).collect();
        assert_eq!(values, ["", "/opt/custom/zsh", "/bin/bash"]);
        assert!(options[0].label.starts_with("System default ("));
        assert_eq!(options[1].label.as_ref(), "zsh");
    }

    #[test]
    fn reset_section_only_touches_that_section() {
        let mut s = Settings::default();
        s.appearance.theme = "nord".into();
        s.appearance.font_size = 20.0;
        s.appearance.cursor_blink = false;
        s.safety.confirm_quit = ConfirmPolicy::Never;
        s.keybindings.insert("ctrl-x".into(), "tab.new".into());
        reset_section(&mut s, "Appearance");
        assert_eq!(s.appearance.font_size, Settings::default().appearance.font_size);
        assert_eq!(s.appearance.theme, "nord", "the theme is kept");
        assert!(!s.appearance.cursor_blink, "cursor belongs to the Terminal page");
        assert_eq!(s.safety.confirm_quit, ConfirmPolicy::Never);
        reset_section(&mut s, "Terminal");
        assert!(s.appearance.cursor_blink);
        reset_section(&mut s, "Safety");
        assert_eq!(s.safety.confirm_quit, ConfirmPolicy::Always);
        reset_section(&mut s, "Keybindings");
        assert!(s.keybindings.is_empty());
    }
}
