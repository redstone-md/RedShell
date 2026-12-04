//! Single-line text input.
//!
//! The editing state lives in [`LineEditor`]; this view maps keys, mouse and
//! the platform input handler (typing, IME composition) onto it and paints
//! the text, selection and caret. Emits [`InputEvent`]s so owners (pickers,
//! search, settings) react without knowing about key handling.
//!
//! A [masked](TextInput::masked) input (passwords) paints a bullet per
//! character and keeps its text off the clipboard.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, SharedString, Style, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, px, relative, size,
};

use crate::components::icon::{Icon, IconName};
use crate::components::line_editor::{LineEditor, Motion, utf16_to_byte};
use crate::theme::{ThemeExt, alpha};

actions!(text_input, [SelectAll, Copy, Cut, Paste]);

const CONTEXT: &str = "TextInput";
const CARET_WIDTH: Pixels = px(1.5);
/// What a masked input shows for each character.
const BULLET: char = '•';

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
    /// Shift+Tab.
    BackTab,
}

pub struct TextInput {
    focus: FocusHandle,
    editor: LineEditor,
    placeholder: SharedString,
    prefix: Option<IconName>,
    masked: bool,
    /// The shaped text and where it was painted, for mouse hit-testing and
    /// placing the IME candidate window.
    last_layout: Option<(ShapedLine, Bounds<Pixels>)>,
    /// How far the text is scrolled left to keep the caret in view.
    scroll_x: Pixels,
    /// A mouse drag is selecting text.
    selecting: bool,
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
            editor: LineEditor::default(),
            placeholder: "".into(),
            prefix: None,
            masked: false,
            last_layout: None,
            scroll_x: px(0.),
            selecting: false,
        }
    }

    /// Select-all and clipboard keys (Cmd on macOS, Ctrl elsewhere, plus the
    /// Ctrl/Shift+Insert and Shift+Delete pairs and the terminal's
    /// Ctrl+Shift+C/V on Windows and Linux). They are bound in the input's
    /// own context, so they win over app-wide bindings on the same keys;
    /// install them with the app's other bindings.
    pub fn key_bindings() -> Vec<KeyBinding> {
        let primary = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
        let mut bindings = vec![
            KeyBinding::new(&format!("{primary}-a"), SelectAll, Some(CONTEXT)),
            KeyBinding::new(&format!("{primary}-c"), Copy, Some(CONTEXT)),
            KeyBinding::new(&format!("{primary}-x"), Cut, Some(CONTEXT)),
            KeyBinding::new(&format!("{primary}-v"), Paste, Some(CONTEXT)),
        ];
        if !cfg!(target_os = "macos") {
            bindings.extend([
                KeyBinding::new("ctrl-insert", Copy, Some(CONTEXT)),
                KeyBinding::new("shift-insert", Paste, Some(CONTEXT)),
                KeyBinding::new("shift-delete", Cut, Some(CONTEXT)),
                KeyBinding::new("ctrl-shift-c", Copy, Some(CONTEXT)),
                KeyBinding::new("ctrl-shift-v", Paste, Some(CONTEXT)),
            ]);
        }
        bindings
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn prefix(mut self, icon: IconName) -> Self {
        self.prefix = Some(icon);
        self
    }

    /// Shows bullets instead of the text and turns off copy and cut.
    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn value(&self) -> &str {
        self.editor.text()
    }

    /// Replaces the text and puts the caret at its end.
    pub fn set_value(&mut self, v: impl Into<String>, cx: &mut Context<Self>) {
        self.edit(cx, |e| e.set_text(&v.into()));
    }

    /// Selects the whole text, so typing replaces it.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, LineEditor::select_all);
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    /// Applies an edit, announcing a text change to subscribers.
    fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut LineEditor)) {
        let before = self.editor.text().to_owned();
        f(&mut self.editor);
        if self.editor.text() != before {
            cx.emit(InputEvent::Changed(self.editor.text().to_owned()));
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let mac = cfg!(target_os = "macos");
        // Word-wise: Option on macOS, Ctrl elsewhere (Alt too, as in shells).
        let by_word = m.alt || (!mac && m.control);
        // Cmd+arrows and Cmd+Backspace work on the whole line on macOS.
        let by_line = mac && m.platform;
        // While an input method composes, its keys are its own.
        if self.editor.marked().is_some() && !m.control && !m.alt && !m.platform {
            return;
        }
        let motion = |back: bool| match (back, by_line, by_word) {
            (true, true, _) => Motion::Home,
            (false, true, _) => Motion::End,
            (true, false, true) => Motion::WordLeft,
            (false, false, true) => Motion::WordRight,
            (true, false, false) => Motion::Left,
            (false, false, false) => Motion::Right,
        };
        match k.key.as_str() {
            "enter" if m.control || m.platform => cx.emit(InputEvent::SubmitStrong),
            "enter" => cx.emit(InputEvent::Submit),
            "escape" => cx.emit(InputEvent::Cancel),
            "up" => cx.emit(InputEvent::Up),
            "down" => cx.emit(InputEvent::Down),
            "tab" if m.shift => cx.emit(InputEvent::BackTab),
            "tab" => cx.emit(InputEvent::Tab),
            "n" if m.control => cx.emit(InputEvent::Down),
            "p" if m.control => cx.emit(InputEvent::Up),
            "left" => self.edit(cx, |e| e.move_caret(motion(true), m.shift)),
            "right" => self.edit(cx, |e| e.move_caret(motion(false), m.shift)),
            "home" => self.edit(cx, |e| e.move_caret(Motion::Home, m.shift)),
            "end" => self.edit(cx, |e| e.move_caret(Motion::End, m.shift)),
            // Emacs-style line keys (Ctrl+A is Select All outside macOS).
            "a" if m.control => self.edit(cx, |e| e.move_caret(Motion::Home, m.shift)),
            "e" if m.control => self.edit(cx, |e| e.move_caret(Motion::End, m.shift)),
            "backspace" => self.edit(cx, |e| e.delete(motion(true))),
            "delete" => self.edit(cx, |e| e.delete(motion(false))),
            "w" if m.control => self.edit(cx, |e| e.delete(Motion::WordLeft)),
            "u" if m.control => self.edit(cx, |e| e.delete(Motion::Home)),
            // Text reaches the platform input handler (`replace_text_in_range`).
            _ => return,
        }
        cx.stop_propagation();
    }

    fn select_all_action(&mut self, _: &SelectAll, _w: &mut Window, cx: &mut Context<Self>) {
        self.select_all(cx);
    }

    fn copy(&mut self, _: &Copy, _w: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        let selected = self.editor.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_owned()));
        }
    }

    fn cut(&mut self, _: &Cut, _w: &mut Window, cx: &mut Context<Self>) {
        if !self.masked && !self.editor.selection().is_empty() {
            let mut taken = String::new();
            self.edit(cx, |e| taken = e.take_selection());
            cx.write_to_clipboard(ClipboardItem::new_string(taken));
        }
    }

    fn paste(&mut self, _: &Paste, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.edit(cx, |e| e.insert(&text));
        }
    }

    /// Where text offset `offset` falls in what is painted.
    fn shown_offset(&self, offset: usize) -> usize {
        if self.masked { mask_offset(self.editor.text(), offset) } else { offset }
    }

    /// The text offset of `shown`, an offset in what is painted.
    fn unmasked_offset(&self, shown: usize) -> usize {
        if self.masked { unmask_offset(self.editor.text(), shown) } else { shown }
    }

    /// Text offset under a window position (the placeholder counts as empty).
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        match &self.last_layout {
            Some((line, bounds)) if !self.editor.text().is_empty() => {
                self.unmasked_offset(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
            }
            _ => 0,
        }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        let offset = self.offset_at(ev.position);
        self.selecting = ev.click_count == 1;
        let masked = self.masked;
        self.edit(cx, |e| match ev.click_count {
            1 => e.move_to(offset, ev.modifiers.shift),
            // Words would give away where a masked text has spaces.
            2 if !masked => e.select_word_at(offset),
            _ => e.select_all(),
        });
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && ev.dragging() {
            let offset = self.offset_at(ev.position);
            self.edit(cx, |e| e.move_to(offset, true));
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _w: &mut Window, _cx: &mut Context<Self>) {
        self.selecting = false;
    }
}

/// Byte offset in a masked text's bullets of byte `offset` in `text`.
fn mask_offset(text: &str, offset: usize) -> usize {
    text[..offset].chars().count() * BULLET.len_utf8()
}

/// Byte offset in `text` of byte `shown` in its bullets.
fn unmask_offset(text: &str, shown: usize) -> usize {
    text.char_indices().nth(shown / BULLET.len_utf8()).map_or(text.len(), |(i, _)| i)
}

/// Typing, IME commits and pre-edit text from the platform.
impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.editor.range_from_utf16(&range_utf16);
        *adjusted_range = Some(self.editor.range_to_utf16(&range));
        Some(self.editor.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.editor.range_to_utf16(&self.editor.selection()),
            reversed: self.editor.is_reversed(),
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.editor.marked().map(|r| self.editor.range_to_utf16(&r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, LineEditor::unmark);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match range_utf16 {
            Some(r) => {
                let range = self.editor.range_from_utf16(&r);
                self.edit(cx, |e| e.replace(range, text));
            }
            None => self.edit(cx, |e| e.insert(text)),
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = match range_utf16 {
            Some(r) => self.editor.range_from_utf16(&r),
            None => self.editor.marked().unwrap_or_else(|| self.editor.selection()),
        };
        // The selection is given in UTF-16 units of `new_text`.
        let selected =
            new_selected_range_utf16.map(|r| utf16_to_byte(new_text, r.start)..utf16_to_byte(new_text, r.end));
        self.edit(cx, |e| e.replace_and_mark(range, new_text, selected));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, _) = self.last_layout.as_ref()?;
        let range = self.editor.range_from_utf16(&range_utf16);
        let x = |i| bounds.left() + line.x_for_index(self.shown_offset(i)) - self.scroll_x;
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_at(point);
        Some(self.editor.offset_to_utf16(offset))
    }
}

/// Paints the input's text, selection and caret, and registers the input
/// handler; scrolls the text horizontally so the caret stays visible.
struct TextLine {
    input: Entity<TextInput>,
}

struct TextLinePaint {
    line: ShapedLine,
    scroll_x: Pixels,
    selection: Range<Pixels>,
    caret_x: Pixels,
}

impl IntoElement for TextLine {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextLine {
    type RequestLayoutState = ();
    type PrepaintState = TextLinePaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style { flex_grow: 1., ..Default::default() };
        style.min_size.width = px(0.).into();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let ui = *cx.theme().ui();
        let input = self.input.read(cx);
        let editor = &input.editor;
        let style = window.text_style();
        let (text, color) = if editor.text().is_empty() {
            (input.placeholder.clone(), ui.muted_foreground.into())
        } else if input.masked {
            (SharedString::from(BULLET.to_string().repeat(editor.text().chars().count())), style.color)
        } else {
            (SharedString::from(editor.text().to_owned()), style.color)
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match editor.marked().map(|r| input.shown_offset(r.start)..input.shown_offset(r.end)) {
            Some(marked) => {
                let underline = UnderlineStyle { color: Some(color), thickness: px(1.), wavy: false };
                [
                    TextRun { len: marked.start, ..run.clone() },
                    TextRun { len: marked.len(), underline: Some(underline), ..run.clone() },
                    TextRun { len: text.len() - marked.end, ..run },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect()
            }
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text, font_size, &runs, None);

        let width = bounds.size.width;
        let caret_x = line.x_for_index(input.shown_offset(editor.caret()));
        let mut scroll_x = input.scroll_x;
        if caret_x - scroll_x > width - CARET_WIDTH {
            scroll_x = caret_x - width + CARET_WIDTH;
        }
        scroll_x = scroll_x.min(caret_x).min((line.width - width + CARET_WIDTH).max(px(0.))).max(px(0.));
        let sel = editor.selection();
        let selection = line.x_for_index(input.shown_offset(sel.start))..line.x_for_index(input.shown_offset(sel.end));
        TextLinePaint { line, scroll_x, selection, caret_x }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t = cx.theme();
        let ui = *t.ui();
        let caret_h = t.ui_size + px(4.);
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let origin_x = bounds.left() - state.scroll_x;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if state.selection.start < state.selection.end {
                let start = point(origin_x + state.selection.start, bounds.top());
                let end = point(origin_x + state.selection.end, bounds.bottom());
                window.paint_quad(fill(Bounds::from_corners(start, end), alpha(ui.primary, 0.3)));
            }
            state.line.paint(point(origin_x, bounds.top()), bounds.size.height, window, cx).ok();
            if focus.is_focused(window) {
                let top = bounds.top() + (bounds.size.height - caret_h) / 2.;
                let caret = Bounds::new(point(origin_x + state.caret_x, top), size(CARET_WIDTH, caret_h));
                window.paint_quad(fill(caret, Hsla::from(ui.primary)));
            }
        });
        let line = state.line.clone();
        let scroll_x = state.scroll_x;
        self.input.update(cx, |input, _| {
            input.last_layout = Some((line, bounds));
            input.scroll_x = scroll_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let focused = self.focus.is_focused(window);
        div()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::select_all_action))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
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
            .child(TextLine { input: cx.entity() })
    }
}

#[cfg(test)]
mod tests {
    use super::{mask_offset, unmask_offset};

    #[test]
    fn masked_offsets_map_characters_to_bullets_and_back() {
        let text = "aé€😀b";
        let bullets = "•".repeat(text.chars().count());
        for (n, (offset, _)) in text.char_indices().chain([(text.len(), ' ')]).enumerate() {
            let shown = mask_offset(text, offset);
            assert_eq!(shown, bullets.char_indices().nth(n).map_or(bullets.len(), |(i, _)| i));
            assert_eq!(unmask_offset(text, shown), offset);
        }
    }
}
