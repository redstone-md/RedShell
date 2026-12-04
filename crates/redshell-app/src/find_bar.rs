//! The find bar floating in a terminal pane's top-right corner.
//!
//! It only collects the query and navigation intents and shows the match
//! count; the owning [`crate::terminal_view::TerminalView`] runs the search.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, SharedString, Subscription,
    Window, div, px,
};
use redshell_terminal::{SearchDirection, SearchQuery, SearchStatus};
use redshell_ui::{Button, ButtonSize, ButtonVariant, IconName, InputEvent, TextInput, ThemeExt};

#[derive(Debug, Clone, PartialEq)]
pub enum FindEvent {
    /// The query or its options changed.
    Query(SearchQuery),
    Step(SearchDirection),
    Close,
}

/// Result of the last search, shown next to the input.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FindStatus {
    #[default]
    Idle,
    Found(SearchStatus),
    Invalid,
}

pub struct FindBar {
    input: Entity<TextInput>,
    case_sensitive: bool,
    regex: bool,
    status: FindStatus,
    _sub: Subscription,
}

impl EventEmitter<FindEvent> for FindBar {}

impl Focusable for FindBar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).placeholder("Find"));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _window, cx| match ev {
            InputEvent::Changed(_) => this.emit_query(cx),
            InputEvent::Submit | InputEvent::Up => cx.emit(FindEvent::Step(SearchDirection::Older)),
            InputEvent::Down => cx.emit(FindEvent::Step(SearchDirection::Newer)),
            InputEvent::Cancel => cx.emit(FindEvent::Close),
            InputEvent::SubmitStrong | InputEvent::Tab | InputEvent::BackTab => {}
        });
        input.read(cx).focus(window);
        Self { input, case_sensitive: false, regex: false, status: FindStatus::Idle, _sub: sub }
    }

    pub fn focus(&self, window: &mut Window, cx: &App) {
        self.input.read(cx).focus(window);
    }

    pub fn query(&self, cx: &App) -> SearchQuery {
        SearchQuery {
            text: self.input.read(cx).value().to_owned(),
            case_sensitive: self.case_sensitive,
            regex: self.regex,
        }
    }

    /// Replaces the query text (e.g. with the selection when opening).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_value(text, cx));
    }

    pub fn set_status(&mut self, status: FindStatus, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    fn emit_query(&self, cx: &mut Context<Self>) {
        cx.emit(FindEvent::Query(self.query(cx)));
    }

    fn toggle(&mut self, regex: bool, cx: &mut Context<Self>) {
        if regex {
            self.regex = !self.regex;
        } else {
            self.case_sensitive = !self.case_sensitive;
        }
        self.emit_query(cx);
        cx.notify();
    }

    /// Shift+Enter steps towards newer output; Alt+C / Alt+R toggle options.
    /// Runs in the capture phase, before the input's own key handling.
    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        match k.key.as_str() {
            "enter" if m.shift => cx.emit(FindEvent::Step(SearchDirection::Newer)),
            "c" if m.alt && !m.control => self.toggle(false, cx),
            "r" if m.alt && !m.control => self.toggle(true, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for FindBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let has_text = !self.input.read(cx).value().is_empty();
        let (label, error) = match self.status {
            FindStatus::Found(s) if s.total > 0 => (format!("{} of {}", s.current, s.total), false),
            FindStatus::Found(_) if has_text => ("No results".to_owned(), true),
            FindStatus::Invalid => ("Not a valid pattern".to_owned(), true),
            _ => (String::new(), false),
        };
        let toggle = |id: &'static str, icon: IconName, tip: &'static str, on: bool, regex: bool| {
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::Icon)
                .variant(ButtonVariant::Ghost)
                .selected(on)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(regex, cx)))
        };
        let step = |id: &'static str, icon: IconName, tip: &'static str, dir: SearchDirection| {
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::Icon)
                .variant(ButtonVariant::Ghost)
                .tooltip(tip)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(FindEvent::Step(dir))))
        };

        div()
            .id("find-bar")
            .capture_key_down(cx.listener(Self::on_key))
            // Clicks stay in the bar instead of reaching the terminal. Keys must
            // keep propagating: a handled key never reaches the platform input
            // handler that types it into the field, and the terminal already
            // ignores keys while the bar has focus.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(4.))
            .w(px(380.))
            .max_w_full()
            .rounded(t.radius_lg())
            .border_1()
            .border_color(ui.border)
            .bg(ui.popover)
            .shadow_lg()
            .text_color(ui.popover_foreground)
            .child(div().flex_1().min_w(px(80.)).child(self.input.clone()))
            .child(
                div()
                    .flex_none()
                    .min_w(px(64.))
                    .px(px(6.))
                    .text_size(t.text_xs())
                    .text_color(if error { ui.destructive } else { ui.muted_foreground })
                    .child(SharedString::from(label)),
            )
            .child(toggle("find-case", IconName::CaseSensitive, "Match case (Alt+C)", self.case_sensitive, false))
            .child(toggle("find-regex", IconName::Regex, "Regular expression (Alt+R)", self.regex, true))
            .child(step("find-older", IconName::ArrowUp, "Older match (Enter)", SearchDirection::Older))
            .child(step("find-newer", IconName::ArrowDown, "Newer match (Shift+Enter)", SearchDirection::Newer))
            .child(
                Button::new("find-close")
                    .icon(IconName::Close)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Close))),
            )
    }
}
