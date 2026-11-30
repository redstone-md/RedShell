//! Small form controls: switch, segmented control, stepper, section label.

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, ElementId, FontWeight, SharedString, Window, div, px};

use crate::theme::{ThemeExt, alpha, space};

type Handler<T> = Box<dyn Fn(T, &mut Window, &mut App) + 'static>;

/// iOS/shadcn style toggle.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    handler: Option<Handler<bool>>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self { id: id.into(), on, handler: None }
    }
    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _w: &mut Window, cx: &mut App) -> impl IntoElement {
        let ui = *cx.theme().ui();
        let on = self.on;
        let handler = self.handler;
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .w(px(36.))
            .h(px(20.))
            .p(px(2.))
            .rounded_full()
            .cursor_pointer()
            .bg(if on { ui.primary } else { ui.input })
            .hover(|s| s.opacity(0.9))
            .active(|s| s.opacity(0.75))
            .when(on, |d| d.justify_end())
            .on_click(move |_: &ClickEvent, w, cx| {
                if let Some(h) = &handler {
                    h(!on, w, cx)
                }
            })
            .child(
                div()
                    .size(px(16.))
                    .rounded_full()
                    .bg(if on { ui.primary_foreground } else { ui.background })
                    .shadow_sm(),
            )
    }
}

/// Exclusive choice between a few options.
#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    options: Vec<(SharedString, SharedString)>,
    selected: SharedString,
    handler: Option<Handler<SharedString>>,
}

impl Segmented {
    /// `options`: (value, label).
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<(SharedString, SharedString)>,
        selected: impl Into<SharedString>,
    ) -> Self {
        Self { id: id.into(), options, selected: selected.into(), handler: None }
    }
    pub fn on_select(mut self, f: impl Fn(SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, _w: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let handler = std::rc::Rc::new(self.handler);
        div().id(self.id).flex().p(px(3.)).gap(space::HALF).rounded(t.radius_md()).bg(ui.muted).children(
            self.options.into_iter().enumerate().map(|(i, (value, label))| {
                let active = value == self.selected;
                let handler = handler.clone();
                div()
                    .id(i)
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(t.radius_sm())
                    .cursor_pointer()
                    .text_size(t.text_sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { ui.foreground } else { ui.muted_foreground })
                    .when(active, |d| d.bg(ui.background).shadow_sm())
                    .when(!active, |d| {
                        d.hover(move |s| s.text_color(ui.foreground).bg(alpha(ui.background, 0.5)))
                            .active(|s| s.opacity(0.8))
                    })
                    .on_click(move |_, w, cx| {
                        if let Some(h) = handler.as_ref() {
                            h(value.clone(), w, cx)
                        }
                    })
                    .child(label)
            }),
        )
    }
}

/// `[-] value [+]` numeric stepper.
#[derive(IntoElement)]
pub struct Stepper {
    id: ElementId,
    value: SharedString,
    unit: Option<SharedString>,
    handler: Option<Handler<i32>>,
}

impl Stepper {
    pub fn new(id: impl Into<ElementId>, value: impl Into<SharedString>) -> Self {
        Self { id: id.into(), value: value.into(), unit: None, handler: None }
    }
    /// Unit shown muted after the value (`px`, `%`, `days`…).
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }
    /// Called with -1 or +1.
    pub fn on_step(mut self, f: impl Fn(i32, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Stepper {
    fn render(self, _w: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let handler = std::rc::Rc::new(self.handler);
        let btn = |id: &'static str, label: &'static str, delta: i32| {
            let handler = handler.clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(t.radius_sm())
                .cursor_pointer()
                .hover(move |s| s.bg(ui.accent).text_color(ui.accent_foreground))
                .active(|s| s.opacity(0.75))
                .on_click(move |_, w, cx| {
                    if let Some(h) = handler.as_ref() {
                        h(delta, w, cx)
                    }
                })
                .child(label)
        };
        div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(space::HALF)
            .p(space::HALF)
            .rounded(t.radius_md())
            .border_1()
            .border_color(ui.border)
            .text_size(t.text_sm())
            .child(btn("dec", "−", -1))
            .child(
                div()
                    .min_w(px(64.))
                    .flex()
                    .justify_center()
                    .items_baseline()
                    .gap(px(3.))
                    .font_family(t.mono_font.clone())
                    .child(self.value)
                    .children(self.unit.map(|u| div().text_size(t.text_xs()).text_color(ui.muted_foreground).child(u))),
            )
            .child(btn("inc", "+", 1))
    }
}

/// Muted uppercase label above a group of rows.
pub fn section_label(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    div()
        .px(space::S2_5)
        .pt(px(14.))
        .pb(space::S1_5)
        .text_size(t.text_xs())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.ui().muted_foreground)
        .child(label.into().to_uppercase())
}

/// Settings row: label + description on the left, control on the right.
pub fn setting_row(
    label: impl Into<SharedString>,
    description: Option<&str>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let t = cx.theme();
    let ui = *t.ui();
    div()
        .flex()
        .items_center()
        .gap(space::S4)
        .py(space::S2_5)
        .border_b_1()
        .border_color(alpha(ui.border, 0.6))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.))
                .child(div().text_size(t.text_sm()).font_weight(FontWeight::MEDIUM).child(label.into()))
                .children(description.map(|d| {
                    div().text_size(t.text_xs()).text_color(ui.muted_foreground).child(SharedString::from(d.to_owned()))
                })),
        )
        .child(control)
        .into_any_element()
}

/// Thin divider.
pub fn separator(cx: &App) -> impl IntoElement {
    div().h(px(1.)).w_full().bg(cx.theme().ui().border)
}
