//! Small status label.

use gpui::prelude::*;
use gpui::{App, FontWeight, Hsla, SharedString, Window, div, px};

use crate::theme::{ThemeExt, alpha};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeVariant {
    #[default]
    Secondary,
    Primary,
    Outline,
    Destructive,
    Success,
}

#[derive(IntoElement)]
pub struct Badge {
    label: SharedString,
    variant: BadgeVariant,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), variant: BadgeVariant::default() }
    }
    pub fn variant(mut self, v: BadgeVariant) -> Self {
        self.variant = v;
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let (bg, fg, border): (Hsla, Hsla, Hsla) = match self.variant {
            BadgeVariant::Secondary => (ui.secondary.into(), ui.secondary_foreground.into(), alpha(ui.border, 0.0)),
            BadgeVariant::Primary => (alpha(ui.primary, 0.15), ui.primary.into(), alpha(ui.primary, 0.3)),
            BadgeVariant::Outline => (alpha(ui.background, 0.0), ui.muted_foreground.into(), ui.border.into()),
            BadgeVariant::Destructive => {
                (alpha(ui.destructive, 0.15), ui.destructive.into(), alpha(ui.destructive, 0.3))
            }
            BadgeVariant::Success => (alpha(ui.chart_2, 0.15), ui.chart_2.into(), alpha(ui.chart_2, 0.3)),
        };
        div()
            .flex_none()
            .px(px(6.))
            .py(px(1.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_size(t.text_xs())
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .child(self.label)
    }
}
