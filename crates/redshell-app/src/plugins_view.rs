//! The list of loaded plugins. It holds the keyboard while open, and Esc
//! or a click beside it closes it ([`DismissEvent`]).

use gpui::prelude::*;
use gpui::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, Window, div, px,
};
use redshell_ui::{IconName, ListItem, Modal, ThemeExt, modal_header};

use crate::state::AppState;

pub struct PluginList {
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for PluginList {}

impl Focusable for PluginList {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PluginList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { focus }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(DismissEvent);
            cx.stop_propagation();
        }
    }
}

impl Render for PluginList {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let state = cx.global::<AppState>();
        let plugins: Vec<_> = state.plugins.plugins().cloned().collect();
        let dir = state.paths.plugins_dir().display().to_string();
        let this = cx.entity().downgrade();
        Modal::new("plugins")
            .width(px(560.))
            .on_backdrop_click(move |_, cx| {
                this.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
            })
            .child(
                div()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(modal_header(
                        "Plugins",
                        Some(format!("To install a plugin, put its folder in {dir}").into()),
                        cx,
                    ))
                    .child(
                        div()
                            .id("plugin-list")
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(plugins.into_iter().map(|p| {
                                ListItem::new(
                                    SharedString::from(format!("plugin-{}", p.id)),
                                    format!("{} {}", p.name, p.version),
                                )
                                .icon(IconName::Puzzle)
                                .subtitle(if p.description.is_empty() {
                                    p.id.clone()
                                } else {
                                    p.description.clone()
                                })
                            })),
                    )
                    .child(
                        div()
                            .px(px(24.))
                            .pb(px(16.))
                            .text_size(t.text_xs())
                            .text_color(ui.muted_foreground)
                            .child("Plugins can add commands, themes, snippets and things to open in a new tab."),
                    ),
            )
    }
}
