//! Native tmux / screen session manager.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString, Subscription,
    Task, Window, div, px,
};
use redshell_core::LaunchProfile;
use redshell_remote::{MuxSession, MuxWindow};
use redshell_ui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, ListItem, Modal, TextInput,
    ThemeExt, alpha, section_label,
};

use crate::state::AppState;

#[derive(Debug, Clone, PartialEq)]
pub enum MuxEvent {
    Attach(LaunchProfile),
    /// Attach through tmux control mode (`target` is a target key).
    AttachNative {
        target: String,
        session: String,
    },
    RequestKill {
        target: String,
        session: String,
    },
    Close,
}

enum Listing {
    Loading,
    Ready(Vec<(MuxSession, Vec<MuxWindow>)>),
    Failed(String),
}

pub struct MuxManager {
    focus: FocusHandle,
    targets: Vec<(String, String)>,
    target: String,
    listing: Listing,
    program: &'static str,
    new_name: Entity<TextInput>,
    _load: Option<Task<()>>,
    _sub: Subscription,
}

impl EventEmitter<MuxEvent> for MuxManager {}

impl Focusable for MuxManager {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MuxManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let targets = cx.global::<AppState>().mux_targets();
        let new_name = cx.new(|cx| TextInput::new(cx).placeholder("new session name"));
        let sub = cx.subscribe_in(&new_name, window, |this: &mut Self, _, ev: &InputEvent, _w, cx| match ev {
            InputEvent::Submit => this.create(cx),
            InputEvent::Cancel => cx.emit(MuxEvent::Close),
            _ => {}
        });
        let mut this = Self {
            focus,
            target: "local".into(),
            targets,
            listing: Listing::Loading,
            program: "tmux",
            new_name,
            _load: None,
            _sub: sub,
        };
        this.reload(cx);
        this
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(client) = cx.global::<AppState>().mux_client(&self.target) else { return };
        self.program = client.mux.program();
        self.listing = Listing::Loading;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let sessions = client.sessions()?;
            Ok::<_, anyhow::Error>(
                sessions
                    .into_iter()
                    .map(|s| {
                        let windows = client.windows(&s.name).unwrap_or_default();
                        (s, windows)
                    })
                    .collect::<Vec<_>>(),
            )
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.listing = match result {
                    Ok(list) => Listing::Ready(list),
                    Err(err) => Listing::Failed(format!("{err:#}")),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn attach(&self, session: &str, cx: &mut Context<Self>) {
        if let Some(client) = cx.global::<AppState>().mux_client(&self.target) {
            cx.emit(MuxEvent::Attach(client.attach_profile(session)));
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.new_name.read(cx).value().trim().to_owned();
        let name = if name.is_empty() { format!("redshell-{}", chrono::Local::now().format("%H%M%S")) } else { name };
        self.attach(&name, cx);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(MuxEvent::Close);
            cx.stop_propagation();
        }
    }
}

impl Render for MuxManager {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let targets = self.targets.clone().into_iter().map(|(key, label)| {
            let active = key == self.target;
            let icon = if key == "local" { IconName::Monitor } else { IconName::Server };
            ListItem::new(SharedString::from(format!("target-{key}")), label)
                .icon(icon)
                .dense(true)
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.target = key.clone();
                    this.reload(cx);
                }))
        });

        let body: gpui::AnyElement = match &self.listing {
            Listing::Loading => {
                div().p(px(20.)).text_color(ui.muted_foreground).child("Loading sessions…").into_any_element()
            }
            Listing::Failed(err) => div()
                .p(px(16.))
                .m(px(12.))
                .rounded(t.radius_md())
                .bg(alpha(ui.destructive, 0.1))
                .text_color(ui.destructive)
                .text_size(t.text_sm())
                .child(SharedString::from(err.clone()))
                .into_any_element(),
            Listing::Ready(list) if list.is_empty() => div()
                .p(px(20.))
                .text_color(ui.muted_foreground)
                .text_size(t.text_sm())
                .child(SharedString::from(format!(
                    "No {} sessions on this target yet. Create one below.",
                    self.program
                )))
                .into_any_element(),
            Listing::Ready(list) => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .children(list.iter().enumerate().map(|(i, (s, windows))| {
                    let name = s.name.clone();
                    let native_name = s.name.clone();
                    let native_target = self.target.clone();
                    let kill_name = s.name.clone();
                    let target = self.target.clone();
                    let program = self.program;
                    let meta = format!(
                        "{} window{}{}",
                        s.windows,
                        if s.windows == 1 { "" } else { "s" },
                        if s.attached { " · attached elsewhere" } else { "" }
                    );
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .p(px(12.))
                        .rounded(t.radius_lg())
                        .border_1()
                        .border_color(ui.border)
                        .bg(ui.card)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(px(32.))
                                        .rounded(t.radius_md())
                                        .bg(alpha(ui.muted, 0.8))
                                        .child(
                                            Icon::new(IconName::LayoutGrid).size(IconSize::Medium).color(ui.foreground),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(SharedString::from(s.name.clone())),
                                        )
                                        .child(
                                            div()
                                                .text_size(t.text_xs())
                                                .text_color(ui.muted_foreground)
                                                .child(SharedString::from(meta)),
                                        ),
                                )
                                .child(
                                    Button::new(("attach", i))
                                        .label("Attach")
                                        .size(ButtonSize::Sm)
                                        .variant(ButtonVariant::Secondary)
                                        .tooltip(format!("Open {program} attach in a new tab"))
                                        .on_click(cx.listener(move |this, _, _, cx| this.attach(&name, cx))),
                                )
                                .when(program == "tmux", |d| {
                                    d.child(
                                        Button::new(("attach-native", i))
                                            .label("Attach natively")
                                            .size(ButtonSize::Sm)
                                            .variant(ButtonVariant::Outline)
                                            .tooltip("tmux windows become RedShell tabs and panes")
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(MuxEvent::AttachNative {
                                                    target: native_target.clone(),
                                                    session: native_name.clone(),
                                                })
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(("kill", i))
                                        .icon(IconName::Trash)
                                        .size(ButtonSize::Icon)
                                        .variant(ButtonVariant::GhostDestructive)
                                        .tooltip("Kill session…")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(MuxEvent::RequestKill {
                                                target: target.clone(),
                                                session: kill_name.clone(),
                                            })
                                        })),
                                ),
                        )
                        .when(!windows.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .pl(px(42.))
                                    .children(windows.iter().map(|w| window_chip(w, &t))),
                            )
                        })
                }))
                .into_any_element(),
        };

        let this = cx.entity().downgrade();
        Modal::new("mux")
            .width(px(820.))
            .on_backdrop_click(move |_, cx| {
                this.update(cx, |_, cx| cx.emit(MuxEvent::Close)).ok();
            })
            .child(
                div()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .min_h(px(320.))
                    .max_h(px(560.))
                    .child(
                        div()
                            .id("mux-targets")
                            .overflow_y_scroll()
                            .w(px(230.))
                            .p(px(8.))
                            .border_r_1()
                            .border_color(ui.border)
                            .bg(ui.sidebar)
                            .child(section_label("Targets", cx))
                            .children(targets),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(16.))
                                    .py(px(12.))
                                    .border_b_1()
                                    .border_color(ui.border)
                                    .child(
                                        div()
                                            .flex_1()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(SharedString::from(format!("{} sessions", self.program))),
                                    )
                                    .child(
                                        Button::new("refresh")
                                            .label("Refresh")
                                            .icon(IconName::Refresh)
                                            .size(ButtonSize::Sm)
                                            .variant(ButtonVariant::Outline)
                                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                                    ),
                            )
                            .child(div().id("mux-list").flex_1().min_h_0().overflow_y_scroll().child(body))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .p(px(12.))
                                    .border_t_1()
                                    .border_color(ui.border)
                                    .child(div().flex_1().child(self.new_name.clone()))
                                    .child(
                                        Button::new("create")
                                            .label("New session")
                                            .icon(IconName::Plus)
                                            .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                                    ),
                            ),
                    ),
            )
    }
}

/// A tmux window as a quiet chip; the active window gets a primary dot.
fn window_chip(w: &MuxWindow, t: &ActiveTheme) -> impl IntoElement {
    let ui = *t.ui();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded(t.radius_sm())
        .border_1()
        .border_color(ui.border)
        .bg(alpha(ui.muted, if w.active { 0.9 } else { 0.4 }))
        .text_size(t.text_xs())
        .text_color(if w.active { ui.foreground } else { ui.muted_foreground })
        .when(w.active, |d| d.child(div().size(px(6.)).rounded_full().bg(ui.primary)))
        .child(SharedString::from(format!("{}: {}", w.index, w.name)))
}
