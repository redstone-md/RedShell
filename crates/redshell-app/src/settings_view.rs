//! Settings panel. Every control writes through [`update_settings`], which
//! saves `config.toml` and re-applies the change live.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    PathPromptOptions, SharedString, Subscription, Window, div, px,
};
use redshell_theme::Theme;
use redshell_ui::{Button, ButtonSize, ButtonVariant, IconName, Modal, StyledExt, ThemeExt, alpha};

use crate::picker::{Picker, PickerEvent, PickerItem, PickerKind};
use crate::state::{AppState, update_settings};

mod options;
mod pages;
mod servers;
use options::{Tab, follows_system, font_choices, pick_theme};
use pages::reset_section;
use servers::{Notice, ServersPage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
    EditFile,
    ImportTheme,
    RevealConfig,
    /// A toast for the window: its title and details.
    Notice(String, Option<String>),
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
    /// The Servers page, once shown; it keeps its dialogs and typed text.
    servers: Option<(Entity<ServersPage>, Subscription)>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some((_, picker, _)) = &self.font_picker {
            return picker.focus_handle(cx);
        }
        let dialog = self.servers.as_ref().and_then(|(page, _)| page.read(cx).dialog_focus(cx));
        dialog.unwrap_or_else(|| self.focus.clone())
    }
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { focus, tab: Tab::Appearance, font_picker: None, reset_armed: None, servers: None }
    }

    /// Turns to the Servers page, signing in to server `sign_in` there.
    pub fn show_servers(&mut self, sign_in: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = Tab::Servers;
        if let Some(key) = sign_in {
            let page = self.servers_page(window, cx);
            page.update(cx, |page, cx| page.sign_in(key, window, cx));
        }
        cx.notify();
    }

    /// The Servers page, made the first time it is shown.
    fn servers_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ServersPage> {
        if let Some((page, _)) = &self.servers {
            return page.clone();
        }
        let page = cx.new(|cx| ServersPage::new(window, cx));
        let sub = cx.subscribe(&page, |_, _, Notice(title, detail): &Notice, cx| {
            cx.emit(SettingsEvent::Notice(title.clone(), detail.clone()));
        });
        self.servers = Some((page.clone(), sub));
        page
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
                subtitle: if mono { "Monospaced".into() } else { String::new() },
                keywords: if mono { "mono".into() } else { String::new() },
                title: name.clone(),
                id: name,
                ..Default::default()
            })
            .collect();
        let title = match target {
            FontTarget::Terminal => "Terminal font",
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
                        Tab::Keys => "Restores every default shortcut",
                        _ => "Only the settings on this page",
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.reset_armed == Some(tab) {
                            this.reset_armed = None;
                            update_settings(cx, |s| reset_section(s, tab));
                        } else {
                            this.reset_armed = Some(tab);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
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
        let picked = theme.clone();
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
            .on_click(move |_, _w, cx| update_settings(cx, |s| pick_theme(&mut s.appearance, &picked)))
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
                            .font_weight(FontWeight::MEDIUM)
                            .truncate_line()
                            .child(theme.name.clone()),
                    ),
            )
    }

    /// The theme cards; the chosen ones (two while following the system)
    /// are outlined.
    fn theme_cards(cx: &mut Context<Self>) -> AnyElement {
        let a = &cx.global::<AppState>().settings.appearance;
        let chosen: Vec<String> = if follows_system(a) {
            [&a.theme_light, &a.theme_dark].into_iter().flatten().cloned().collect()
        } else {
            vec![cx.theme().theme.id.clone()]
        };
        let themes: Vec<Theme> = cx.global::<AppState>().themes.iter().cloned().collect();
        div()
            .flex()
            .flex_wrap()
            .gap(px(10.))
            .pt(px(12.))
            .children(themes.iter().map(|th| Self::theme_card(th, chosen.contains(&th.id), cx)))
            .into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        // The Servers page is not a list of settings, and has nothing to reset.
        let (body, reset): (Vec<AnyElement>, Option<AnyElement>) = if self.tab == Tab::Servers {
            (vec![self.servers_page(window, cx).into_any_element()], None)
        } else {
            let rows = self.tab.rows(&cx.global::<AppState>().settings);
            (rows.into_iter().filter_map(|row| row.render(cx)).collect(), Some(self.reset_button(cx)))
        };
        let dialog =
            self.servers.as_ref().filter(|_| self.tab == Tab::Servers).and_then(|(page, _)| page.read(cx).dialog());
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
                            .children(Tab::ALL.into_iter().map(|tab| {
                                let active = tab == self.tab;
                                Button::new(tab.label())
                                    .label(tab.label())
                                    .icon(tab.icon())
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
                                    .label("Edit config file")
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
                            .children(reset),
                    ),
            );
        // The font picker and the sign-in dialogs open on top of the settings card.
        div()
            .absolute()
            .inset_0()
            .child(modal)
            .children(self.font_picker.as_ref().map(|(_, p, _)| p.clone()))
            .children(dialog)
    }
}
