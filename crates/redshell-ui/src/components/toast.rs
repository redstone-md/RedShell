//! Transient notifications (sonner-style stack, bottom right).

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Animation, AnimationExt, App, FontWeight, SharedString, Window, div, ease_out_quint, px};

use crate::components::button::{Button, ButtonSize, ButtonVariant};
use crate::components::icon::{Icon, IconName, IconSize};
use crate::theme::ThemeExt;

type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// A button on a toast (e.g. "Copy").
#[derive(Clone)]
pub struct ToastAction {
    pub label: SharedString,
    pub run: ActionFn,
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToastAction").field("label", &self.label).finish()
    }
}

impl ToastAction {
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label: label.into(), run: Rc::new(run) }
    }

    /// Copies `text` to the clipboard.
    pub fn copy(text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new("Copy", move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: SharedString,
    pub body: Option<SharedString>,
    pub action: Option<ToastAction>,
    pub created: Instant,
}

impl Toast {
    /// Toasts with an action stay longer, so there is time to use it.
    pub fn lifetime(&self) -> Duration {
        if self.action.is_some() { Toasts::LIFETIME * 2 } else { Toasts::LIFETIME }
    }
}

/// Holds live toasts; owners call [`Toasts::prune`] on a timer.
#[derive(Debug, Default)]
pub struct Toasts {
    next: u64,
    items: Vec<Toast>,
}

impl Toasts {
    pub const LIFETIME: Duration = Duration::from_millis(4200);

    pub fn push(&mut self, kind: ToastKind, title: impl Into<SharedString>, body: Option<String>) {
        self.push_with_action(kind, title, body, None);
    }

    pub fn push_with_action(
        &mut self,
        kind: ToastKind,
        title: impl Into<SharedString>,
        body: Option<String>,
        action: Option<ToastAction>,
    ) {
        self.next += 1;
        self.items.push(Toast {
            id: self.next,
            kind,
            title: title.into(),
            body: body.map(Into::into),
            action,
            created: Instant::now(),
        });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    /// Drops expired toasts; returns whether anything changed.
    pub fn prune(&mut self) -> bool {
        let before = self.items.len();
        self.items.retain(|t| t.created.elapsed() < t.lifetime());
        before != self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn render(&self, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let ui = *t.ui();
        div().absolute().bottom(px(40.)).right(px(16.)).flex().flex_col().gap(px(8.)).w(px(340.)).children(
            self.items.iter().map(|toast| {
                let (accent, icon) = match toast.kind {
                    ToastKind::Info => (ui.foreground, IconName::Info),
                    ToastKind::Success => (ui.chart_2, IconName::Check),
                    ToastKind::Error => (ui.destructive, IconName::CircleAlert),
                };
                div()
                    .id(("toast", toast.id as usize))
                    .flex()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(t.radius_lg())
                    .border_1()
                    .border_color(ui.border)
                    .bg(ui.popover)
                    .shadow_lg()
                    .text_color(ui.popover_foreground)
                    .text_size(t.text_sm())
                    .child(div().flex_none().pt(px(1.)).child(Icon::new(icon).size(IconSize::Medium).color(accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(toast.title.clone()))
                            .children(toast.body.clone().map(|b| div().text_color(ui.muted_foreground).child(b))),
                    )
                    .children(toast.action.clone().map(|action| {
                        let run = action.run.clone();
                        div().flex_none().child(
                            Button::new(("toast-action", toast.id as usize))
                                .label(action.label)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, window, cx| run(window, cx)),
                        )
                    }))
                    .with_animation(
                        ("toast-in", toast.id as usize),
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                        |el, d| el.opacity(d).ml(px(24.0 * (1.0 - d))),
                    )
            }),
        )
    }
}
