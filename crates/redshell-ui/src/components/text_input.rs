//! Single-line text input.
//!
//! Lightweight by design: keyboard editing, clipboard paste and a caret.
//! Emits [`InputEvent`]s so owners (pickers, search, settings) react
//! without knowing about key handling.

use gpui::prelude::*;
use gpui::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, Window, div, px,
};

use crate::components::icon::{Icon, IconName};
use crate::theme::ThemeExt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    Changed(String),
    Submit,
    /// Ctrl/Cmd+Enter (used for "confirm destructive").
    SubmitStrong,
    Cancel,
    Up,
    Down,
    Tab,
}

pub struct TextInput {
    focus: FocusHandle,
    value: String,
    /// Caret position in bytes.
    caret: usize,
    placeholder: SharedString,
    masked: bool,
    prefix: Option<IconName>,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            value: String::new(),
            caret: 0,
            placeholder: "".into(),
            masked: false,
            prefix: None,
        }
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn prefix(mut self, icon: IconName) -> Self {
        self.prefix = Some(icon);
        self
    }

    pub fn masked(mut self, m: bool) -> Self {
        self.masked = m;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, v: impl Into<String>, cx: &mut Context<Self>) {
        self.value = v.into();
        self.caret = self.value.len();
        cx.emit(InputEvent::Changed(self.value.clone()));
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    fn prev_boundary(&self, from: usize) -> usize {
        self.value[..from].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, from: usize) -> usize {
        self.value[from..].chars().next().map_or(from, |c| from + c.len_utf8())
    }

    fn word_start(&self, from: usize) -> usize {
        let head = &self.value[..from];
        let trimmed = head.trim_end();
        trimmed.rfind(|c: char| c.is_whitespace() || "/-_.".contains(c)).map_or(0, |i| i + 1)
    }

    fn insert(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        self.value.insert_str(self.caret, &clean);
        self.caret += clean.len();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let cmd = m.control || m.platform;
        let before = self.value.clone();
        match k.key.as_str() {
            "enter" if cmd => cx.emit(InputEvent::SubmitStrong),
            "enter" => cx.emit(InputEvent::Submit),
            "escape" => cx.emit(InputEvent::Cancel),
            "up" => cx.emit(InputEvent::Up),
            "down" => cx.emit(InputEvent::Down),
            "tab" => cx.emit(InputEvent::Tab),
            "n" if m.control => cx.emit(InputEvent::Down),
            "p" if m.control => cx.emit(InputEvent::Up),
            "left" if cmd => self.caret = self.word_start(self.caret),
            "left" => self.caret = self.prev_boundary(self.caret),
            "right" => self.caret = self.next_boundary(self.caret),
            "home" => self.caret = 0,
            "a" if m.control && !m.platform => self.caret = 0,
            "end" => self.caret = self.value.len(),
            "e" if m.control => self.caret = self.value.len(),
            "backspace" if cmd || m.alt => {
                let start = self.word_start(self.caret);
                self.value.replace_range(start..self.caret, "");
                self.caret = start;
            }
            "w" if m.control => {
                let start = self.word_start(self.caret);
                self.value.replace_range(start..self.caret, "");
                self.caret = start;
            }
            "u" if m.control => {
                self.value.replace_range(..self.caret, "");
                self.caret = 0;
            }
            "backspace" => {
                let start = self.prev_boundary(self.caret);
                self.value.replace_range(start..self.caret, "");
                self.caret = start;
            }
            "delete" => {
                let end = self.next_boundary(self.caret);
                self.value.replace_range(self.caret..end, "");
            }
            "v" if cmd => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.insert(&text);
                }
            }
            "c" if cmd => cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone())),
            _ => {
                if cmd {
                    return;
                }
                match k.key_char.as_deref() {
                    Some(ch) if !ch.is_empty() => self.insert(ch),
                    _ => return,
                }
            }
        }
        cx.stop_propagation();
        if self.value != before {
            cx.emit(InputEvent::Changed(self.value.clone()));
        }
        cx.notify();
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let focused = self.focus.is_focused(window);
        let shown: String = if self.masked { "•".repeat(self.value.chars().count()) } else { self.value.clone() };
        let caret = if self.masked { self.value[..self.caret].chars().count() * '•'.len_utf8() } else { self.caret };
        let (head, tail) = shown.split_at(caret.min(shown.len()));
        let caret_el = div().w(px(1.5)).h(t.ui_size + px(4.)).bg(if focused {
            ui.primary
        } else {
            ui.muted_foreground.with_alpha(0.0)
        });

        let body = if self.value.is_empty() {
            div()
                .flex()
                .items_center()
                .child(caret_el)
                .child(div().text_color(ui.muted_foreground).child(self.placeholder.clone()))
        } else {
            div()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .child(div().child(SharedString::from(head.to_owned())))
                .child(caret_el)
                .child(div().child(SharedString::from(tail.to_owned())))
        };

        div()
            .track_focus(&self.focus)
            .key_context("TextInput")
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .overflow_hidden()
            .rounded(t.radius_md())
            .border_1()
            .border_color(if focused { ui.ring } else { ui.input })
            .when(focused, |d| d.shadow(t.focus_ring()))
            .bg(ui.background.with_alpha(0.0))
            .text_size(t.ui_size)
            .text_color(ui.foreground)
            .cursor_text()
            .children(self.prefix.map(|icon| Icon::new(icon).color(ui.muted_foreground)))
            .child(body)
    }
}
