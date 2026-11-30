//! Transient notifications (sonner-style stack, bottom right).

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Animation, AnimationExt, App, FontWeight, SharedString, div, ease_out_quint, px};

use crate::theme::ThemeExt;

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
    pub created: Instant,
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
        self.next += 1;
        self.items.push(Toast {
            id: self.next,
            kind,
            title: title.into(),
            body: body.map(Into::into),
            created: Instant::now(),
        });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    /// Drops expired toasts; returns whether anything changed.
    pub fn prune(&mut self) -> bool {
        let before = self.items.len();
        self.items.retain(|t| t.created.elapsed() < Self::LIFETIME);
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
                let accent = match toast.kind {
                    ToastKind::Info => ui.primary,
                    ToastKind::Success => ui.chart_2,
                    ToastKind::Error => ui.destructive,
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
                    .child(div().w(px(3.)).rounded_full().bg(accent))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(toast.title.clone()))
                            .children(toast.body.clone().map(|b| div().text_color(ui.muted_foreground).child(b))),
                    )
                    .with_animation(
                        ("toast-in", toast.id as usize),
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                        |el, d| el.opacity(d).ml(px(24.0 * (1.0 - d))),
                    )
            }),
        )
    }
}
