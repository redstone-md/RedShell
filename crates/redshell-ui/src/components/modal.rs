//! Modal surfaces: backdrop + animated card, and a confirmation body.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, App, ElementId, FontWeight, Pixels, SharedString, Window, div, ease_out_quint,
    px, relative,
};

use crate::theme::{ThemeExt, alpha};

type BackdropHandler = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Full-window backdrop that centres `content` near the top (command
/// palette style) or in the middle. Clicks on the backdrop are swallowed.
///
/// The card never exceeds [`Modal::MAX_WIDTH`] / [`Modal::MAX_HEIGHT`] of the
/// window, so content taller than that must scroll inside the card (give the
/// scrolling child `overflow_y_scroll` and let it shrink).
#[derive(IntoElement)]
pub struct Modal {
    id: ElementId,
    width: Pixels,
    top: bool,
    content: Vec<AnyElement>,
    on_backdrop: Option<BackdropHandler>,
}

impl Modal {
    /// Largest share of the window the card takes horizontally.
    pub const MAX_WIDTH: f32 = 0.95;
    /// Largest share of the window the card takes vertically.
    pub const MAX_HEIGHT: f32 = 0.9;

    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), width: px(560.), top: false, content: Vec::new(), on_backdrop: None }
    }
    pub fn width(mut self, w: Pixels) -> Self {
        self.width = w;
        self
    }
    /// Anchor near the top (palette / search) instead of the centre.
    pub fn top(mut self) -> Self {
        self.top = true;
        self
    }
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.content.push(el.into_any_element());
        self
    }
    pub fn on_backdrop_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_backdrop = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Modal {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let on_backdrop = self.on_backdrop;
        let card = div()
            .id("modal-card")
            .occlude()
            .flex()
            .flex_col()
            .w(self.width)
            .max_w(relative(Self::MAX_WIDTH))
            .max_h(relative(Self::MAX_HEIGHT))
            .overflow_hidden()
            .rounded(t.radius_xl())
            .border_1()
            .border_color(ui.border)
            .bg(ui.popover)
            .text_color(ui.popover_foreground)
            .font_family(t.ui_font.clone())
            .shadow_2xl()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(self.content)
            .with_animation(
                SharedString::from(format!("{:?}-in", self.id)),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                |el, d| el.opacity(d).mt(px(8.0 * (1.0 - d))),
            );

        let scrim_id = format!("{:?}-scrim", self.id);
        let mut backdrop =
            div().id(self.id).occlude().absolute().inset_0().flex().flex_col().items_center().bg(t.backdrop());
        backdrop = if self.top { backdrop.pt(px(84.)) } else { backdrop.justify_center() };
        if let Some(f) = on_backdrop {
            backdrop = backdrop.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| f(window, cx));
        }
        backdrop.child(card).with_animation(
            SharedString::from(scrim_id),
            Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
            |el, d| el.opacity(d),
        )
    }
}

/// Header block for modal cards.
pub fn modal_header(title: impl Into<SharedString>, description: Option<SharedString>, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    let ui = *t.ui();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(24.))
        .pt(px(22.))
        .pb(px(8.))
        .child(div().text_size(t.ui_size + px(3.)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .children(description.map(|d| div().text_size(t.text_sm()).text_color(ui.muted_foreground).child(d)))
}

/// Footer with right-aligned actions and an optional hint (e.g.
/// [`key_hints`](crate::key_hints)) on the left.
pub fn modal_footer(children: Vec<AnyElement>, hint: Option<AnyElement>, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    let ui = *t.ui();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(24.))
        .py(px(14.))
        .mt(px(16.))
        .border_t_1()
        .border_color(ui.border)
        .bg(alpha(ui.muted, 0.35))
        .child(div().flex_1().min_w_0().text_size(t.text_xs()).text_color(ui.muted_foreground).children(hint))
        .children(children)
}
