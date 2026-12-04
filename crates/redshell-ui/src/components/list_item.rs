//! Row used in pickers, the sidebar and search results.

use gpui::prelude::*;
use std::ops::Range;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, HighlightStyle, MouseButton, MouseDownEvent, Pixels,
    SharedString, StyledText, Window, div, px,
};

use crate::components::icon::{Icon, IconName};
use crate::styled::StyledExt;
use crate::theme::{ThemeExt, alpha, space};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type RightClickHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ListItem {
    id: ElementId,
    icon: Option<IconName>,
    title: SharedString,
    subtitle: Option<SharedString>,
    selected: bool,
    dimmed: bool,
    accent_icon: bool,
    end: Vec<AnyElement>,
    on_click: Option<ClickHandler>,
    on_right_click: Option<RightClickHandler>,
    dense: bool,
    highlights: Vec<Range<usize>>,
}

impl ListItem {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            title: title.into(),
            subtitle: None,
            selected: false,
            dimmed: false,
            accent_icon: false,
            end: Vec::new(),
            on_click: None,
            on_right_click: None,
            dense: false,
            highlights: Vec::new(),
        }
    }
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Paints the icon in the primary colour even when not selected.
    pub fn accent_icon(mut self, a: bool) -> Self {
        self.accent_icon = a;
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
    /// Byte ranges of the title to emphasise (e.g. search matches).
    pub fn title_highlights(mut self, ranges: Vec<Range<usize>>) -> Self {
        self.highlights = ranges.into_iter().filter(|r| r.start < r.end && r.end <= self.title.len()).collect();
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
    /// Runs on a right mouse button press, e.g. to open a context menu.
    pub fn on_right_click(mut self, f: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_right_click = Some(Box::new(f));
        self
    }

    /// Fixed row height, so scrolling lists can be sized to whole rows.
    pub fn height(has_subtitle: bool, dense: bool) -> Pixels {
        px(match (has_subtitle, dense) {
            (true, false) => 48.,
            (false, false) => 36.,
            (true, true) => 42.,
            (false, true) => 32.,
        })
    }

    /// Height of a list showing at most `max` worth of whole rows.
    pub fn fit_rows(rows: impl IntoIterator<Item = bool>, dense: bool, max: Pixels) -> Pixels {
        let mut total = px(0.);
        for has_subtitle in rows {
            let h = Self::height(has_subtitle, dense);
            if total + h > max {
                break;
            }
            total += h;
        }
        total
    }
}

impl RenderOnce for ListItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        // Hover is a light wash; the (keyboard) selection is a full accent
        // fill plus a primary bar on the left, so the two never look alike.
        let hover = alpha(ui.accent, 0.4);
        let mut row = div()
            .id(self.id)
            .relative()
            .flex()
            .items_center()
            .gap(space::S2_5)
            .w_full()
            .min_w_0()
            .px(space::S2_5)
            .h(Self::height(self.subtitle.is_some(), self.dense))
            .rounded(t.radius_md())
            .cursor_pointer()
            .text_size(t.text_sm())
            .text_color(ui.foreground)
            .active(|s| s.opacity(0.85));
        if self.selected {
            row = row
                .bg(ui.accent)
                .text_color(ui.accent_foreground)
                .child(div().absolute().left_0().top(px(6.)).bottom(px(6.)).w(px(2.)).rounded_full().bg(ui.primary));
        } else {
            row = row.hover(move |s| s.bg(hover));
        }
        if self.dimmed {
            row = row.opacity(0.55);
        }
        if let Some(handler) = self.on_click {
            row = row.on_click(handler);
        }
        if let Some(handler) = self.on_right_click {
            row = row.on_mouse_down(MouseButton::Right, handler);
        }
        let icon_color = if self.accent_icon || self.selected { ui.primary } else { ui.muted_foreground };
        let mark = HighlightStyle {
            color: Some(ui.primary.into()),
            background_color: Some(alpha(ui.primary, 0.14)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let title: AnyElement = if self.highlights.is_empty() {
            self.title.into_any_element()
        } else {
            StyledText::new(self.title)
                .with_highlights(self.highlights.into_iter().map(|r| (r, mark)))
                .into_any_element()
        };
        row.children(self.icon.map(|icon| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(t.radius_sm())
                .bg(alpha(ui.muted, 0.8))
                .child(Icon::new(icon).color(icon_color))
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(div().w_full().font_weight(FontWeight::MEDIUM).truncate_line().child(title))
                .children(self.subtitle.map(|s| {
                    div().w_full().text_size(t.text_xs()).text_color(ui.muted_foreground).truncate_line().child(s)
                })),
        )
        .children(self.end)
    }
}
