//! Small popover shown on hover via GPUI's `.tooltip()`.

use gpui::prelude::*;
use gpui::{AnyView, App, Context, FontWeight, SharedString, Window, div, px};

use crate::theme::ThemeExt;

/// A title with an optional muted second line (e.g. a path or a shortcut).
pub struct Tooltip {
    title: SharedString,
    meta: Option<SharedString>,
}

impl Tooltip {
    /// Builder for `.tooltip(Tooltip::text("Close tab"))`.
    pub fn text(title: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::with_meta(title, None::<SharedString>)
    }

    /// Builder for a tooltip with a second, muted line.
    pub fn with_meta(
        title: impl Into<SharedString>,
        meta: Option<impl Into<SharedString>>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let title = title.into();
        let meta = meta.map(Into::into).filter(|m: &SharedString| !m.is_empty());
        move |_, cx| cx.new(|_| Tooltip { title: title.clone(), meta: meta.clone() }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        // GPUI positions tooltips at the cursor; the margin keeps the card
        // clear of the pointer.
        div().pl(px(10.)).pt(px(16.)).child(
            // Block layout: a flex column measures a wrapping title before
            // its width is known and leaves room for one line only.
            div()
                .max_w(px(420.))
                .px(px(8.))
                .py(px(5.))
                .rounded(t.radius_md())
                .border_1()
                .border_color(ui.border)
                .bg(ui.popover)
                .text_color(ui.popover_foreground)
                .font_family(t.ui_font.clone())
                .text_size(t.text_xs())
                .shadow_md()
                .child(div().font_weight(FontWeight::MEDIUM).child(self.title.clone()))
                .children(self.meta.clone().map(|m| div().mt(px(2.)).text_color(ui.muted_foreground).child(m))),
        )
    }
}
