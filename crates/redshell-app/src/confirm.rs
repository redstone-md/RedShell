//! The "are you sure?" dialog. RedShell is deliberately hard to close:
//! Enter and Esc *cancel*; confirming needs a click or Ctrl/⌘+Enter, and
//! optionally typing a word.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, Subscription, Window, div,
    px,
};
use redshell_ui::{
    Button, ButtonVariant, InputEvent, Modal, TextInput, ThemeExt, key_hints, modal_footer, modal_header,
};

/// What happens when the user confirms.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmAction {
    CloseTab(usize),
    /// Close several tabs at once (by tab id).
    CloseTabs(Vec<usize>),
    ClosePane(gpui::EntityId),
    CloseWindow,
    Quit,
    /// Paste `text` into the pane `view`, if it is still open.
    Paste {
        view: gpui::EntityId,
        text: String,
    },
    KillMux {
        target: String,
        session: String,
    },
    /// Close a native tmux tab and leave its window running.
    DetachNative(usize),
    /// Close a native tmux tab and kill its tmux window.
    KillNative(usize),
    /// Delete the saved SSH host `name`; `from_editor` when asked from its
    /// editor, which is reopened on cancel.
    DeleteHost {
        name: String,
        from_editor: bool,
    },
    /// Create a key pair (there is none yet) and install it on SSH host `host`.
    CreateKey {
        host: String,
    },
    /// Delete `paths` (folders with their contents) on the host of the file
    /// browser `browser`, which is shown again either way.
    DeleteFiles {
        browser: gpui::Entity<crate::sftp_view::FileBrowser>,
        paths: Vec<String>,
    },
    /// Kill a session on a RedShell server.
    KillServerSession(redshell_app::remote::SessionRef),
    /// Replace server `server`'s host of that name with `host`.
    ReplaceServerHost {
        server: String,
        host: Box<redshell_protocol::SshHost>,
    },
    /// Delete a recorded session; `reopen` is the list to return to.
    DeleteSession {
        session: redshell_core::SessionId,
        reopen: HistoryList,
    },
}

/// Which history list a confirmation came from (it is reopened afterwards,
/// whether the user confirmed or cancelled).
#[derive(Debug, Clone, PartialEq)]
pub enum HistoryList {
    Browser,
    Search(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmEvent {
    Confirmed(ConfirmAction),
    Cancelled,
}

pub struct ConfirmDialog {
    title: SharedString,
    body: SharedString,
    confirm_label: SharedString,
    action: ConfirmAction,
    /// A second, destructive choice shown next to the default one.
    alternative: Option<(SharedString, ConfirmAction)>,
    typed: Option<(String, Entity<TextInput>)>,
    focus: FocusHandle,
    destructive: bool,
    _sub: Option<Subscription>,
}

impl EventEmitter<ConfirmEvent> for ConfirmDialog {}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.typed {
            Some((_, input)) => input.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl ConfirmDialog {
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        action: ConfirmAction,
        typed_word: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let (typed, sub) = match typed_word.filter(|w| !w.is_empty()) {
            Some(word) => {
                let placeholder = format!("Type “{word}” to confirm");
                let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder));
                let sub = cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, _w, cx| match ev {
                    InputEvent::Cancel | InputEvent::Submit => cx.emit(ConfirmEvent::Cancelled),
                    InputEvent::SubmitStrong => this.try_confirm(cx),
                    InputEvent::Changed(_) => cx.notify(),
                    _ => {}
                });
                input.read(cx).focus(window);
                (Some((word, input)), Some(sub))
            }
            None => {
                focus.focus(window);
                (None, None)
            }
        };
        let destructive = !matches!(
            action,
            ConfirmAction::Paste { .. } | ConfirmAction::DetachNative(_) | ConfirmAction::CreateKey { .. }
        );
        Self {
            title: title.into(),
            body: body.into(),
            confirm_label: confirm_label.into(),
            action,
            alternative: None,
            typed,
            focus,
            destructive,
            _sub: sub,
        }
    }

    /// Adds a second (destructive) button; the main action stays the default.
    pub fn with_alternative(mut self, label: impl Into<SharedString>, action: ConfirmAction) -> Self {
        self.alternative = Some((label.into(), action));
        self
    }

    fn word_ok(&self, cx: &App) -> bool {
        self.typed.as_ref().is_none_or(|(word, input)| input.read(cx).value().trim().eq_ignore_ascii_case(word))
    }

    fn try_confirm(&mut self, cx: &mut Context<Self>) {
        if self.word_ok(cx) {
            cx.emit(ConfirmEvent::Confirmed(self.action.clone()));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let m = ev.keystroke.modifiers;
        match ev.keystroke.key.as_str() {
            "enter" if m.control || m.platform => self.try_confirm(cx),
            "enter" | "escape" => cx.emit(ConfirmEvent::Cancelled),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ok = self.word_ok(cx);
        let t = cx.theme().clone();
        let ui = *t.ui();
        let confirm_key = if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" };
        let shortcut = key_hints([(confirm_key, "confirm"), ("escape", "cancel")], cx).into_any_element();
        let this = cx.entity().downgrade();
        let this2 = this.clone();
        let alternative = self.alternative.clone().map(|(label, action)| {
            let this = this.clone();
            Button::new("alternative")
                .label(label)
                .variant(ButtonVariant::Destructive)
                .disabled(!ok)
                .on_click(move |_, _, cx| {
                    let action = action.clone();
                    this.update(cx, |_, cx| cx.emit(ConfirmEvent::Confirmed(action))).ok();
                })
                .into_any_element()
        });
        Modal::new("confirm").width(px(460.)).child(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .child(modal_header(self.title.clone(), Some(self.body.clone()), cx))
                .children(self.typed.as_ref().map(|(_, input)| div().px(px(24.)).pt(px(8.)).child(input.clone())))
                .child(modal_footer(
                    [Button::new("cancel")
                        .label("Cancel")
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |_, cx| cx.emit(ConfirmEvent::Cancelled)).ok();
                        })
                        .into_any_element()]
                    .into_iter()
                    .chain(alternative)
                    .chain([Button::new("confirm")
                        .label(self.confirm_label.clone())
                        .variant(if self.destructive { ButtonVariant::Destructive } else { ButtonVariant::Primary })
                        .disabled(!ok)
                        .on_click(move |_, _, cx| {
                            this2.update(cx, |this, cx| this.try_confirm(cx)).ok();
                        })
                        .into_any_element()])
                    .collect(),
                    Some(shortcut),
                    cx,
                ))
                .text_color(ui.popover_foreground),
        )
    }
}
