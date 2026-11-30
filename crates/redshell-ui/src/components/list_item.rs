//! Row used in pickers, the sidebar and search results.

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, ElementId, FontWeight, SharedString, Window, div, px};

use crate::theme::{ThemeExt, alpha};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ListItem {
    id: ElementId,
    glyph: Option<SharedString>,
    title: SharedString,
    subtitle: Option<SharedString>,
    selected: bool,
    dimmed: bool,
    accent_glyph: bool,
    end: Vec<AnyElement>,
    on_click: Option<ClickHandler>,
    dense: bool,
}

impl ListItem {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            glyph: None,
            title: title.into(),
            subtitle: None,
            selected: false,
            dimmed: false,
            accent_glyph: false,
            end: Vec::new(),
            on_click: None,
            dense: false,
        }
    }
    pub fn glyph(mut self, g: impl Into<SharedString>) -> Self {
        self.glyph = Some(g.into());
        self
    }
    pub fn accent_glyph(mut self, a: bool) -> Self {
        self.accent_glyph = a;
        self
    }
    pub fn subtitle(mut self, s: impl Into<SharedString>) -> Self {
        let s = s.into();
        if !s.is_empty() {
            self.subtitle = Some(s);
        }
        self
    }
    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }
    pub fn dimmed(mut self, d: bool) -> Self {
        self.dimmed = d;
        self
    }
    pub fn dense(mut self, d: bool) -> Self {
        self.dense = d;
        self
    }
    pub fn end(mut self, el: impl IntoElement) -> Self {
        self.end.push(el.into_any_element());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ListItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let hover = alpha(ui.accent, 0.7);
        let mut row = div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .px(px(10.))
            .py(px(if self.dense { 4. } else { 7. }))
            .rounded(t.radius_md())
            .cursor_pointer()
            .text_size(t.text_sm())
            .text_color(ui.foreground)
            .hover(move |s| s.bg(hover));
        if self.selected {
            row = row.bg(ui.accent).text_color(ui.accent_foreground);
        }
        if self.dimmed {
            row = row.opacity(0.55);
        }
        if let Some(handler) = self.on_click {
            row = row.on_click(handler);
        }
        let glyph_color = if self.accent_glyph || self.selected { ui.primary } else { ui.muted_foreground };
        row.children(self.glyph.map(|g| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(t.radius_sm())
                .bg(alpha(ui.muted, 0.8))
                .text_color(glyph_color)
                .text_size(t.text_sm())
                .child(g)
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(div().font_weight(FontWeight::MEDIUM).whitespace_nowrap().text_ellipsis().child(self.title))
                .children(self.subtitle.map(|s| {
                    div()
                        .text_size(t.text_xs())
                        .text_color(ui.muted_foreground)
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(s)
                })),
        )
        .children(self.end)
    }
}
