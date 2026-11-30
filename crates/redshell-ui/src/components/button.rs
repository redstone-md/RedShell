//! shadcn-style button.

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, SharedString, Window, div, px};

use crate::components::icon::{Icon, IconName, IconSize};
use crate::components::kbd::Kbd;
use crate::components::tooltip::Tooltip;
use crate::theme::{ThemeExt, alpha, space};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Outline,
    Ghost,
    Destructive,
    /// Ghost button for destructive actions: destructive text, tinted hover.
    GhostDestructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonSize {
    Xs,
    Sm,
    #[default]
    Md,
    /// Square icon button.
    Icon,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: Option<SharedString>,
    icon: Option<IconName>,
    variant: ButtonVariant,
    size: ButtonSize,
    disabled: bool,
    selected: bool,
    kbd: Option<SharedString>,
    full_width: bool,
    align_start: bool,
    on_click: Option<ClickHandler>,
    tooltip: Option<SharedString>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: None,
            icon: None,
            variant: ButtonVariant::default(),
            size: ButtonSize::default(),
            disabled: false,
            selected: false,
            kbd: None,
            full_width: false,
            align_start: false,
            on_click: None,
            tooltip: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// An icon shown before the label (or alone for icon buttons).
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }
    pub fn size(mut self, s: ButtonSize) -> Self {
        self.size = s;
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }
    pub fn kbd(mut self, k: impl Into<SharedString>) -> Self {
        self.kbd = Some(k.into());
        self
    }
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }
    /// Left-aligns icon and label (navigation lists) instead of centring.
    pub fn align_start(mut self) -> Self {
        self.align_start = true;
        self
    }
    pub fn tooltip(mut self, t: impl Into<SharedString>) -> Self {
        self.tooltip = Some(t.into());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        // (background, text, border, hover background, hover text)
        let (bg, fg, border, hover, hover_fg): (Hsla, Hsla, Option<Hsla>, Hsla, Hsla) = match self.variant {
            ButtonVariant::Primary => (
                ui.primary.into(),
                ui.primary_foreground.into(),
                None,
                alpha(ui.primary, 0.9),
                ui.primary_foreground.into(),
            ),
            ButtonVariant::Secondary => (
                ui.secondary.into(),
                ui.secondary_foreground.into(),
                None,
                alpha(ui.secondary, 0.8),
                ui.secondary_foreground.into(),
            ),
            ButtonVariant::Outline => (
                alpha(ui.background, 0.0),
                ui.foreground.into(),
                Some(ui.border.into()),
                ui.accent.into(),
                ui.accent_foreground.into(),
            ),
            ButtonVariant::Ghost => {
                (alpha(ui.background, 0.0), ui.foreground.into(), None, ui.accent.into(), ui.accent_foreground.into())
            }
            ButtonVariant::Destructive => (
                ui.destructive.into(),
                ui.destructive_foreground.into(),
                None,
                alpha(ui.destructive, 0.9),
                ui.destructive_foreground.into(),
            ),
            ButtonVariant::GhostDestructive => (
                alpha(ui.background, 0.0),
                ui.destructive.into(),
                None,
                alpha(ui.destructive, 0.12),
                ui.destructive.into(),
            ),
        };
        let bg = if self.selected { Hsla::from(ui.accent) } else { bg };
        let (h, px_x, text) = match self.size {
            ButtonSize::Xs => (px(22.), space::S1_5, t.text_xs()),
            ButtonSize::Sm => (px(28.), space::S2_5, t.text_sm()),
            ButtonSize::Md => (px(34.), space::S3, t.ui_size),
            ButtonSize::Icon => (px(28.), px(0.), t.ui_size),
        };
        let icon_size = if self.size == ButtonSize::Icon { IconSize::Medium } else { IconSize::Small };
        // Bare ghost icons stay quiet until selected, like shadcn toolbar buttons.
        let icon_color = if self.variant == ButtonVariant::Ghost && self.label.is_none() && !self.selected {
            Hsla::from(ui.muted_foreground)
        } else {
            fg
        };
        let radius = t.radius_md();
        let muted = Hsla::from(ui.muted_foreground);

        let mut el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1_5)
            .h(h)
            .px(px_x)
            .rounded(radius)
            .bg(bg)
            .text_color(fg)
            .text_size(text)
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap();
        el = if self.align_start { el.justify_start() } else { el.justify_center() };
        if self.size == ButtonSize::Icon {
            el = el.w(h);
        }
        if self.full_width {
            el = el.w_full();
        }
        if let Some(b) = border {
            el = el.border_1().border_color(b);
        }
        if let Some(tip) = self.tooltip {
            el = el.tooltip(Tooltip::text(tip));
        }
        if self.disabled {
            el = el.opacity(0.5).cursor_not_allowed();
        } else {
            el = el
                .cursor_pointer()
                .hover(move |s| s.bg(hover).text_color(hover_fg))
                .active(move |s| s.bg(hover).opacity(0.8));
            if let Some(handler) = self.on_click {
                el = el.on_click(move |ev, window, cx| {
                    cx.stop_propagation();
                    handler(ev, window, cx)
                });
            }
        }
        let children: Vec<AnyElement> = [
            self.icon.map(|i| Icon::new(i).size(icon_size).color(icon_color).into_any_element()),
            self.label.map(|l| div().child(l).into_any_element()),
            self.kbd.map(|k| Kbd::new(k).color(muted).into_any_element()),
        ]
        .into_iter()
        .flatten()
        .collect();
        el.children(children)
    }
}
