//! The rows of each Settings page. A row knows how to draw itself and
//! which settings it edits, so a page's reset restores exactly the
//! settings its rows show, including rows hidden until another setting
//! makes them relevant.

use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div, px};
use redshell_core::settings::{Settings, SidebarSection, WindowBackground};
use redshell_ui::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, IconName, Kbd, Segmented, Select, SelectOption, Stepper,
    StyledExt, Switch, ThemeExt, alpha, section_label, setting_row,
};

use super::options::{Choice, FONT_WEIGHTS, Tab, follows_system, set_follow_system, shell_options, step_retention};
use super::{FontTarget, SettingsEvent, SettingsView};
use crate::commands::{COMMANDS, key_for, keymap};
use crate::state::{AppState, update_settings};

/// One setting: how to read it and how to write it.
pub struct Field<T> {
    get: fn(&Settings) -> T,
    set: fn(&mut Settings, T),
}

impl<T> Clone for Field<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Field<T> {}

/// The [`Field`] at a path below [`Settings`], e.g. `field!(terminal.visual_bell)`.
macro_rules! field {
    ($($path:ident).+) => {
        Field { get: |s: &Settings| Clone::clone(&s.$($path).+), set: |s: &mut Settings, v| s.$($path).+ = v }
    };
}

type Render = Box<dyn FnOnce(&mut Context<SettingsView>) -> AnyElement>;
/// Restores settings (the first argument) from the defaults (the second).
type Reset = Box<dyn Fn(&mut Settings, &Settings)>;

/// One row of a page.
pub struct Row {
    /// `None` for a row that is hidden now (it still resets).
    render: Option<Render>,
    resets: Vec<Reset>,
}

impl Row {
    /// A row drawn by `render` that resets nothing.
    fn custom(render: impl FnOnce(&mut Context<SettingsView>) -> AnyElement + 'static) -> Self {
        Self { render: Some(Box::new(render)), resets: Vec::new() }
    }

    /// Resets `field` without showing anything.
    fn reset_only<T: 'static>(field: Field<T>) -> Self {
        Self { render: None, resets: Vec::new() }.resets(field)
    }

    fn section(label: &'static str) -> Self {
        Self::custom(move |cx| section_label(label, cx).into_any_element())
    }

    /// A labelled row with the control `control` builds.
    fn setting<E: IntoElement>(
        label: &'static str,
        description: Option<&str>,
        control: impl FnOnce(&mut Context<SettingsView>) -> E + 'static,
    ) -> Self {
        let description = description.map(str::to_owned);
        Self::custom(move |cx| {
            let control = control(cx);
            setting_row(label, description.as_deref(), control, cx)
        })
    }

    /// A switch for `field`.
    fn toggle(
        label: &'static str,
        description: Option<&str>,
        id: &'static str,
        field: Field<bool>,
        s: &Settings,
    ) -> Self {
        let on = (field.get)(s);
        Self::setting(label, description, move |_| {
            Switch::new(id, on).on_toggle(move |on, _w, cx| update_settings(cx, |s| (field.set)(s, on)))
        })
        .resets(field)
    }

    /// Segmented buttons offering every value of `field`.
    fn choice<T: Choice>(
        label: &'static str,
        description: Option<&str>,
        id: &'static str,
        field: Field<T>,
        s: &Settings,
    ) -> Self {
        let value = (field.get)(s);
        Self::setting(label, description, move |_| {
            let options = T::ALL.iter().enumerate().map(|(i, c)| (i.to_string().into(), c.label().into())).collect();
            Segmented::new(id, options, value.index().to_string()).on_select(move |key, _w, cx| {
                if let Some(&value) = key.parse().ok().and_then(|i: usize| T::ALL.get(i)) {
                    update_settings(cx, |s| (field.set)(s, value));
                }
            })
        })
        .resets(field)
    }

    /// A stepper showing `value` and applying `step` (-1 or +1) per click.
    fn stepper(
        label: &'static str,
        description: Option<&str>,
        id: &'static str,
        value: String,
        unit: &'static str,
        step: fn(&mut Settings, i32),
    ) -> Self {
        Self::setting(label, description, move |_| {
            Stepper::new(id, value).unit(unit).on_step(move |d, _w, cx| update_settings(cx, |s| step(s, d)))
        })
    }

    /// A stepper moving `field` by `by` per click, shown through `show`.
    #[allow(clippy::too_many_arguments)]
    fn number(
        label: &'static str,
        description: Option<&str>,
        id: &'static str,
        field: Field<f32>,
        s: &Settings,
        by: f32,
        show: fn(f32) -> String,
        unit: &'static str,
    ) -> Self {
        let value = show((field.get)(s));
        Self::setting(label, description, move |_| {
            Stepper::new(id, value)
                .unit(unit)
                .on_step(move |d, _w, cx| update_settings(cx, |s| (field.set)(s, (field.get)(s) + d as f32 * by)))
        })
        .resets(field)
    }

    /// Also restores `field` when the page is reset.
    fn resets<T: 'static>(mut self, field: Field<T>) -> Self {
        self.resets.push(Box::new(move |s, defaults| (field.set)(s, (field.get)(defaults))));
        self
    }

    /// Shows the row only when `visible`; a hidden row still resets.
    fn shown(mut self, visible: bool) -> Self {
        if !visible {
            self.render = None;
        }
        self
    }

    /// Draws the row, unless it is hidden.
    pub fn render(self, cx: &mut Context<SettingsView>) -> Option<AnyElement> {
        self.render.map(|render| render(cx))
    }
}

/// Whole numbers, as most steppers show their value.
fn whole(v: f32) -> String {
    format!("{v:.0}")
}

/// A fraction as a whole percentage.
fn percent(v: f32) -> String {
    format!("{:.0}", v * 100.0)
}

impl Tab {
    /// The rows of this page for the settings `s`.
    pub fn rows(self, s: &Settings) -> Vec<Row> {
        match self {
            Tab::Appearance => appearance(s),
            Tab::Terminal => terminal(s),
            Tab::Safety => safety(s),
            Tab::Sessions => sessions(s),
            // A page of its own (`servers.rs`): no rows, and nothing to reset.
            Tab::Servers => Vec::new(),
            Tab::Keys => keybindings(s),
        }
    }
}

/// Restores the defaults of the settings a page shows, and only those (the
/// theme and the shell are kept: they have rows but no reset).
pub fn reset_section(settings: &mut Settings, tab: Tab) {
    let defaults = Settings::default();
    for row in tab.rows(settings) {
        for reset in &row.resets {
            reset(settings, &defaults);
        }
    }
}

fn appearance(s: &Settings) -> Vec<Row> {
    [theme(s), typography(s), window(s), layout(s), sidebar(s)].into_iter().flatten().collect()
}

/// The Theme section of the Appearance page; its rows are kept by a reset.
fn theme(s: &Settings) -> Vec<Row> {
    let following = follows_system(&s.appearance);
    vec![
        Row::section("Theme"),
        Row::setting(
            "Match system appearance",
            Some(if following {
                "Pick one light and one dark theme"
            } else {
                "Switch between a light and a dark theme with the system"
            }),
            move |_| {
                Switch::new("follow-system", following).on_toggle(move |on, _w, cx| {
                    let current = cx.theme().theme.clone();
                    update_settings(cx, |s| set_follow_system(&mut s.appearance, on, &current))
                })
            },
        ),
        Row::custom(SettingsView::theme_cards),
        Row::custom(|cx| {
            div()
                .flex()
                .gap(px(8.))
                .pt(px(10.))
                .child(
                    Button::new("import-theme")
                        .label("Import theme from clipboard")
                        .icon(IconName::ClipboardPaste)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .tooltip("Copy a theme's CSS from tweakcn.com first")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ImportTheme))),
                )
                .child(
                    Button::new("reveal-themes")
                        .label("Open config folder")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RevealConfig))),
                )
                .into_any_element()
        }),
    ]
}

fn typography(s: &Settings) -> Vec<Row> {
    let weight = s.appearance.font_weight.to_string();
    vec![
        Row::section("Typography"),
        font_row("Terminal font", Some("Monospaced fonts are listed first"), FontTarget::Terminal, s)
            .resets(field!(appearance.font_family)),
        Row::number("Font size", None, "font-size", field!(appearance.font_size), s, 1.0, whole, "px"),
        Row::setting("Font weight", None, move |_| {
            Select::new(
                "font-weight",
                FONT_WEIGHTS.iter().map(|(w, name)| SelectOption::new(w.to_string(), *name)).collect(),
                weight,
            )
            .on_select(|weight, _w, cx| {
                if let Ok(weight) = weight.parse() {
                    update_settings(cx, |s| s.appearance.font_weight = weight)
                }
            })
        })
        .resets(field!(appearance.font_weight)),
        Row::number(
            "Line height",
            Some("Multiple of the font size"),
            "line-height",
            field!(appearance.line_height),
            s,
            0.05,
            |v| format!("{v:.2}"),
            "×",
        ),
        Row::number(
            "Letter spacing",
            Some("Extra space between characters"),
            "letter-spacing",
            field!(appearance.letter_spacing),
            s,
            0.5,
            |v| format!("{v:.1}"),
            "px",
        ),
        font_row("Interface font", None, FontTarget::Ui, s).resets(field!(appearance.ui_font_family)),
        Row::number("Interface font size", None, "ui-size", field!(appearance.ui_font_size), s, 1.0, whole, "px"),
    ]
}

fn window(s: &Settings) -> Vec<Row> {
    let a = &s.appearance;
    let has_image = a.background_image.is_some();
    let image = a.background_image.as_ref().map(|p| p.display().to_string());
    vec![
        Row::section("Window"),
        Row::choice("Window background", None, "window-bg", field!(appearance.window_background), s),
        Row::number(
            "Background opacity",
            Some("Lower values let more of the desktop show through"),
            "opacity",
            field!(appearance.background_opacity),
            s,
            0.05,
            percent,
            "%",
        )
        .shown(a.window_background != WindowBackground::Opaque),
        Row::setting(
            "Background image",
            Some(image.as_deref().unwrap_or("Shown behind the terminal text in every pane")),
            move |cx| {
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
                    })
            },
        )
        .resets(field!(appearance.background_image)),
        Row::number(
            "Image opacity",
            None,
            "img-opacity",
            field!(appearance.background_image_opacity),
            s,
            0.05,
            percent,
            "%",
        )
        .shown(has_image),
        Row::choice("Image fit", None, "img-fit", field!(appearance.background_image_fit), s).shown(has_image),
    ]
}

fn layout(s: &Settings) -> Vec<Row> {
    vec![
        Row::section("Layout"),
        Row::number("Padding", None, "padding", field!(appearance.padding), s, 2.0, whole, "px"),
        Row::choice("Tab bar", None, "tab-bar", field!(appearance.tab_bar), s),
        Row::toggle("Status bar", None, "statusbar", field!(appearance.show_status_bar), s),
        Row::number(
            "Dim inactive panes",
            Some("How much split panes without focus fade"),
            "pane-dim",
            field!(appearance.inactive_pane_dim),
            s,
            0.05,
            percent,
            "%",
        ),
    ]
}

/// The Sidebar section of the Appearance page.
fn sidebar(s: &Settings) -> Vec<Row> {
    let a = &s.appearance;
    let mut rows = vec![
        Row::section("Sidebar"),
        Row::toggle("Show sidebar", None, "sidebar", field!(appearance.show_sidebar), s),
        // Set by dragging the sidebar's edge.
        Row::reset_only(field!(appearance.sidebar_width)),
        Row::reset_only(field!(appearance.sidebar_sections)),
    ];
    for (i, section) in SidebarSection::ALL.into_iter().enumerate() {
        let description = match section {
            SidebarSection::Multiplexer => Some("tmux or screen sessions on this computer"),
            SidebarSection::Recent => Some("Closed sessions from history"),
            _ => None,
        };
        let on = a.sidebar_sections.contains(&section);
        rows.push(Row::setting(section.label(), description, move |_| {
            Switch::new(("sidebar-section", i), on)
                .on_toggle(move |on, _w, cx| update_settings(cx, |s| s.appearance.set_sidebar_section(section, on)))
        }));
    }
    rows
}

/// A button showing the font of `target` that opens the font picker.
fn font_row(label: &'static str, description: Option<&str>, target: FontTarget, s: &Settings) -> Row {
    let (id, name) = match target {
        FontTarget::Terminal => ("font-family", s.appearance.font_family.clone()),
        FontTarget::Ui => ("ui-font-family", s.appearance.ui_font_family.clone()),
    };
    Row::setting(label, description, move |cx| {
        Button::new(id)
            .label(name)
            .icon(IconName::Type)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Sm)
            .tooltip("Choose from installed fonts")
            .on_click(cx.listener(move |this, _, window, cx| this.open_font_picker(target, window, cx)))
    })
}

fn terminal(s: &Settings) -> Vec<Row> {
    let shell = s.terminal.shell.clone().unwrap_or_default();
    vec![
        Row::section("Cursor"),
        Row::choice("Cursor style", None, "cursor", field!(appearance.cursor_style), s),
        Row::toggle("Blinking cursor", None, "blink", field!(appearance.cursor_blink), s),
        Row::section("Behaviour"),
        Row::toggle(
            "Copy on select",
            Some("Selected text goes to the clipboard immediately"),
            "copy-select",
            field!(terminal.copy_on_select),
            s,
        ),
        Row::toggle("Visual bell", None, "bell", field!(terminal.visual_bell), s),
        Row::toggle(
            "Shell integration",
            Some("Tracks the folder and prompts of bash, zsh, fish and PowerShell in new tabs"),
            "shell-integration",
            field!(terminal.shell_integration),
            s,
        ),
        Row::choice(
            "Close when the program exits",
            Some("On success keeps a pane open when its program fails"),
            "close-on-exit",
            field!(terminal.close_on_exit),
            s,
        ),
        Row::toggle(
            "Upload pasted images",
            Some("Paste Image sends a clipboard image to the agent on an SSH host"),
            "paste-image-upload",
            field!(terminal.paste_image_upload),
            s,
        ),
        Row::toggle("Bold text uses bright colours", None, "bold-bright", field!(appearance.bold_is_bright), s),
        Row::stepper(
            "Scrollback",
            Some("Lines you can scroll back in each pane"),
            "scrollback",
            format!("{}k", s.terminal.scrollback_lines / 1000),
            "lines",
            |s, d| {
                s.terminal.scrollback_lines = (s.terminal.scrollback_lines as i64 + d as i64 * 5000).max(1000) as usize
            },
        )
        .resets(field!(terminal.scrollback_lines)),
        // The shell is kept by a reset.
        Row::setting("Shell", Some("Used for new tabs"), move |cx| {
            Select::new("shell", shell_options(cx.global::<AppState>().all_profiles()), shell).on_select(
                |program, _w, cx| {
                    update_settings(cx, |s| {
                        let shell = (!program.is_empty()).then(|| program.to_string());
                        // Arguments belong to the shell they were written for.
                        if s.terminal.shell != shell {
                            s.terminal.shell = shell;
                            s.terminal.shell_args.clear();
                        }
                    })
                },
            )
        }),
    ]
}

fn safety(s: &Settings) -> Vec<Row> {
    let typed = s.safety.typed_confirmation.is_some();
    vec![
        // Every closing offers every policy: "Several tabs" also asks when
        // closing more than one tab at once (Close Other Tabs).
        Row::section("Confirm before closing"),
        Row::choice(
            "Closing a tab",
            Some("Several tabs: also when closing more than one at once"),
            "p-tab",
            field!(safety.confirm_close_tab),
            s,
        ),
        Row::choice(
            "Closing a window",
            Some("Several tabs: also when more than one tab is open"),
            "p-win",
            field!(safety.confirm_close_window),
            s,
        ),
        Row::choice(
            "Quitting RedShell",
            Some(if cfg!(target_os = "macos") {
                "Confirm with a click or Cmd+Enter; Enter and Esc cancel"
            } else {
                "Confirm with a click or Ctrl+Enter; Enter and Esc cancel"
            }),
            "p-quit",
            field!(safety.confirm_quit),
            s,
        ),
        Row::setting(
            "Require typing “close” to quit",
            Some("An extra check before closing everything at once"),
            move |_| {
                Switch::new("typed", typed).on_toggle(|on, _w, cx| {
                    update_settings(cx, |s| s.safety.typed_confirmation = on.then(|| "close".into()))
                })
            },
        )
        .resets(field!(safety.typed_confirmation)),
        Row::toggle(
            "Confirm multi-line paste",
            Some("Asks before pasting several lines that would run right away"),
            "ml-paste",
            field!(safety.confirm_multiline_paste),
            s,
        ),
        Row::section("Updates"),
        Row::toggle(
            "Check for updates",
            Some("Asks GitHub once a day. Nothing is downloaded or installed."),
            "updates",
            field!(updates.check),
            s,
        ),
    ]
}

fn sessions(s: &Settings) -> Vec<Row> {
    let retain = s.history.retain_days;
    vec![
        Row::section("History"),
        Row::toggle(
            "Record sessions",
            Some("Keeps terminal output so you can search it later. Takes effect after a restart."),
            "hist",
            field!(history.enabled),
            s,
        ),
        Row::toggle("Restore tabs on start", None, "restore", field!(history.restore_tabs), s),
        Row::toggle("Show earlier output in restored tabs", None, "replay", field!(history.restore_scrollback), s),
        Row::stepper(
            "Keep history for",
            Some(
                "Recordings older than this are deleted when RedShell starts. Pinned sessions and open tabs are \
                 always kept, and ∞ keeps everything.",
            ),
            "retain",
            if retain == 0 { "∞".into() } else { retain.to_string() },
            "days",
            |s, d| s.history.retain_days = step_retention(s.history.retain_days, d),
        )
        .resets(field!(history.retain_days)),
        Row::section("Multiplexer"),
        Row::choice(
            "Preferred multiplexer",
            Some("Used locally, over SSH and through WSL on Windows"),
            "mux",
            field!(multiplexer.preferred),
            s,
        ),
        Row::toggle(
            "Keep new tabs running in tmux or screen",
            Some("Tabs survive crashes and restarts and reconnect on their own"),
            "auto-mux",
            field!(multiplexer.auto_attach_local),
            s,
        ),
    ]
}

fn keybindings(s: &Settings) -> Vec<Row> {
    let keys = keymap(&s.keybindings);
    let mut rows = vec![
        Row::reset_only(field!(keybindings)),
        Row::custom(|cx| {
            let t = cx.theme().clone();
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
                        .text_color(t.ui().muted_foreground)
                        .child("You can change these shortcuts in the config file."),
                )
                .child(
                    Button::new("keys-edit")
                        .label("Edit config file")
                        .icon(IconName::Pencil)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::EditFile))),
                )
                .into_any_element()
        }),
    ];
    // Grouped by category, in order of first appearance.
    let mut categories: Vec<&str> = Vec::new();
    for c in COMMANDS {
        if !categories.contains(&c.category) {
            categories.push(c.category);
        }
    }
    for category in categories {
        rows.push(Row::section(category));
        for c in COMMANDS.iter().filter(|c| c.category == category) {
            let key = key_for(c.id, &keys);
            let custom = key.as_ref().is_some_and(|k| s.keybindings.contains_key(k));
            rows.push(Row::custom(move |cx| keybinding_row(c.title, key, custom, cx)));
        }
    }
    rows
}

/// A command and the key that runs it; `custom` when the user chose the key.
fn keybinding_row(
    title: &'static str,
    key: Option<String>,
    custom: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let t = cx.theme().clone();
    let ui = *t.ui();
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(5.))
        .border_b_1()
        .border_color(alpha(ui.border, 0.6))
        .text_size(t.text_sm())
        .child(div().flex_1().min_w_0().truncate_line().child(title))
        .when(custom, |d| d.child(Badge::new("Changed").variant(BadgeVariant::Primary)))
        .child(match key {
            Some(k) => Kbd::new(k).into_any_element(),
            None => div().text_color(ui.muted_foreground).child(SharedString::from("—")).into_any_element(),
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use redshell_core::settings::{CloseOnExit, ConfirmPolicy, WindowBackground};

    #[test]
    fn reset_section_only_touches_that_section() {
        let mut s = Settings::default();
        s.appearance.theme = "nord".into();
        s.appearance.font_size = 20.0;
        s.appearance.cursor_blink = false;
        s.safety.confirm_quit = ConfirmPolicy::Never;
        s.keybindings.insert("ctrl-x".into(), "tab.new".into());
        reset_section(&mut s, Tab::Appearance);
        assert_eq!(s.appearance.font_size, Settings::default().appearance.font_size);
        assert_eq!(s.appearance.theme, "nord", "the theme is kept");
        assert!(!s.appearance.cursor_blink, "cursor belongs to the Terminal page");
        assert_eq!(s.safety.confirm_quit, ConfirmPolicy::Never);
        reset_section(&mut s, Tab::Terminal);
        assert!(s.appearance.cursor_blink);
        reset_section(&mut s, Tab::Safety);
        assert_eq!(s.safety.confirm_quit, ConfirmPolicy::MultipleTabs);
        reset_section(&mut s, Tab::Keys);
        assert!(s.keybindings.is_empty());
    }

    #[test]
    fn every_row_of_the_terminal_page_resets_but_the_shell() {
        let mut s = Settings::default();
        let t = &mut s.terminal;
        (t.copy_on_select, t.visual_bell, t.shell_integration) = (!t.copy_on_select, !t.visual_bell, false);
        (t.paste_image_upload, t.close_on_exit, t.scrollback_lines) = (!t.paste_image_upload, CloseOnExit::Never, 1000);
        t.shell = Some("/bin/zsh".into());
        reset_section(&mut s, Tab::Terminal);
        let defaults = Settings::default().terminal;
        assert_eq!(s.terminal.shell.as_deref(), Some("/bin/zsh"), "the shell is kept");
        assert_eq!(
            s.terminal.clone(),
            redshell_core::settings::TerminalSettings { shell: s.terminal.shell.clone(), ..defaults }
        );
    }

    #[test]
    fn hidden_rows_reset_too() {
        let mut s = Settings::default();
        s.appearance.background_opacity = 0.5;
        s.appearance.background_image_opacity = 0.2;
        s.appearance.sidebar_width = 400.0;
        assert_eq!(s.appearance.window_background, WindowBackground::Opaque, "the opacity row is hidden");
        reset_section(&mut s, Tab::Appearance);
        assert_eq!(s.appearance, redshell_core::settings::AppearanceSettings::default());
    }
}
