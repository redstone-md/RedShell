//! One fuzzy picker for everything: commands, profiles, themes, snippets,
//! history. Owners supply items and react to [`PickerEvent`]s.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription, Window, div,
    px,
};
use redshell_core::fuzzy;
use redshell_ui::{InputEvent, Kbd, ListItem, Modal, TextInput, ThemeExt};

/// What a picker is choosing (tells the owner how to interpret ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Commands,
    Launch,
    Themes,
    Snippets,
    History,
    /// tmux sessions to attach natively (control mode).
    NativeMux,
}

#[derive(Debug, Clone, Default)]
pub struct PickerItem {
    pub id: String,
    pub glyph: String,
    pub title: String,
    pub subtitle: String,
    pub kbd: Option<String>,
    pub dimmed: bool,
    /// Extra text matched by the filter but not shown.
    pub keywords: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PickerEvent {
    Confirmed { kind: PickerKind, id: String, strong: bool },
    Highlighted { kind: PickerKind, id: String },
    Dismissed { kind: PickerKind },
}

pub struct Picker {
    pub kind: PickerKind,
    title: SharedString,
    input: Entity<TextInput>,
    items: Vec<PickerItem>,
    filtered: Vec<usize>,
    selected: usize,
    hint: SharedString,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Picker {
    pub fn new(
        kind: PickerKind,
        title: impl Into<SharedString>,
        placeholder: &str,
        items: Vec<PickerItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.to_owned();
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).prefix("›"));
        let sub = cx.subscribe_in(&input, window, Self::on_input);
        input.read(cx).focus(window);
        let filtered = (0..items.len()).collect();
        Self {
            kind,
            title: title.into(),
            input,
            items,
            filtered,
            selected: 0,
            hint: "↑↓ navigate · ↵ select · esc close".into(),
            scroll: ScrollHandle::new(),
            _sub: sub,
        }
    }

    /// Starts with `id` highlighted (e.g. the current theme).
    pub fn select_id(&mut self, id: &str) {
        if let Some(pos) = self.filtered.iter().position(|&i| self.items[i].id == id) {
            self.selected = pos;
            self.scroll.scroll_to_item(pos);
        }
    }

    /// Replaces the items (for lists that load in the background), keeping
    /// the query.
    pub fn set_items(&mut self, items: Vec<PickerItem>, cx: &mut Context<Self>) {
        let selected = self.current().map(|i| i.id.clone());
        self.items = items;
        let query = self.input.read(cx).value().to_owned();
        self.refilter(&query);
        if let Some(id) = selected {
            self.select_id(&id);
        }
        cx.notify();
    }

    fn refilter(&mut self, query: &str) {
        let indexed: Vec<(usize, &PickerItem)> = self.items.iter().enumerate().collect();
        let scored = fuzzy::filter(query, indexed.iter(), |(_, item)| {
            format!("{} {} {}", item.title, item.subtitle, item.keywords)
        });
        self.filtered = scored.into_iter().map(|(i, _)| *i).collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    fn current(&self) -> Option<&PickerItem> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(len)) as usize;
        self.scroll.scroll_to_item(self.selected);
        if let Some(item) = self.current() {
            cx.emit(PickerEvent::Highlighted { kind: self.kind, id: item.id.clone() });
        }
        cx.notify();
    }

    fn confirm(&mut self, strong: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.current() {
            cx.emit(PickerEvent::Confirmed { kind: self.kind, id: item.id.clone(), strong });
        }
    }

    fn on_input(&mut self, _input: &Entity<TextInput>, ev: &InputEvent, _w: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed(q) => {
                let q = q.clone();
                self.refilter(&q);
                if let Some(item) = self.current() {
                    cx.emit(PickerEvent::Highlighted { kind: self.kind, id: item.id.clone() });
                }
                cx.notify();
            }
            InputEvent::Up => self.move_by(-1, cx),
            InputEvent::Down | InputEvent::Tab => self.move_by(1, cx),
            InputEvent::Submit => self.confirm(false, cx),
            InputEvent::SubmitStrong => self.confirm(true, cx),
            InputEvent::Cancel => cx.emit(PickerEvent::Dismissed { kind: self.kind }),
        }
    }
}

impl Render for Picker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let kind = self.kind;
        let rows = self.filtered.iter().enumerate().map(|(pos, &i)| {
            let item = &self.items[i];
            let id = item.id.clone();
            let mut row = ListItem::new(("pick", pos), item.title.clone())
                .glyph(item.glyph.clone())
                .subtitle(item.subtitle.clone())
                .selected(pos == self.selected)
                .dimmed(item.dimmed)
                .on_click(cx.listener(move |_this, _, _w, cx| {
                    cx.emit(PickerEvent::Confirmed { kind, id: id.clone(), strong: false });
                }));
            if let Some(k) = &item.kbd {
                row = row.end(Kbd::new(k.clone()));
            }
            row
        });
        let empty = self.filtered.is_empty().then(|| {
            div()
                .p(px(24.))
                .flex()
                .justify_center()
                .text_color(ui.muted_foreground)
                .text_size(t.text_sm())
                .child("No matches")
        });

        Modal::new("picker")
            .top()
            .width(px(640.))
            .on_backdrop_click({
                let this = cx.entity().downgrade();
                move |_w, cx| {
                    this.update(cx, |_, cx| cx.emit(PickerEvent::Dismissed { kind })).ok();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .pt(px(12.))
                    .text_size(t.text_xs())
                    .text_color(ui.muted_foreground)
                    .child(self.title.clone())
                    .child(SharedString::from(format!("{} / {}", self.filtered.len(), self.items.len()))),
            )
            .child(div().p(px(10.)).child(self.input.clone()))
            .child(
                div()
                    .id("picker-list")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .max_h(px(420.))
                    .px(px(6.))
                    .pb(px(6.))
                    .children(rows)
                    .children(empty),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(ui.border)
                    .text_size(t.text_xs())
                    .text_color(ui.muted_foreground)
                    .child(self.hint.clone()),
            )
    }
}
