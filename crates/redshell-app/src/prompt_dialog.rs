//! The dialog that answers one question ssh asks through RedShell (see
//! [`redshell_app::askpass`]): a password, a key passphrase, a one-time
//! code, a new host key or a yes/no confirmation.
//!
//! Secrets are typed into a masked input; Enter answers and Escape cancels.
//! Trusting a host key or saying yes takes a click or Ctrl/⌘+Enter: Enter
//! and Escape cancel, as in the other confirmations.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    SharedString, Subscription, Window, div, px,
};
use redshell_app::askpass::{AnsweredBy, AskpassRequest};
use redshell_core::display_path::PathDisplay;
use redshell_remote::{HostKey, Prompt};
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, Modal, Switch, TextInput, ThemeExt,
    key_hints, modal_footer, modal_header, space,
};
use zeroize::Zeroizing;

/// How the user answered.
#[derive(Debug, Clone)]
pub enum PromptEvent {
    /// A typed secret; `remember` keeps it in the keychain.
    Answer {
        secret: Zeroizing<String>,
        remember: bool,
    },
    /// Trust the host key, or yes.
    Yes,
    Cancel,
}

/// What the dialog asks for.
enum Ask {
    /// A secret typed into `input`; `remember` is `None` when it can't be kept.
    Secret {
        input: Entity<TextInput>,
        remember: Option<bool>,
    },
    HostKey(HostKey),
    YesNo,
}

pub struct PromptDialog {
    title: SharedString,
    description: SharedString,
    /// Why the user is asked again, if they are.
    rejected: Option<SharedString>,
    ask: Ask,
    focus: FocusHandle,
    _sub: Option<Subscription>,
}

impl EventEmitter<PromptEvent> for PromptDialog {}

impl Focusable for PromptDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.ask {
            Ask::Secret { input, .. } => input.focus_handle(cx),
            Ask::HostKey(_) | Ask::YesNo => self.focus.clone(),
        }
    }
}

impl PromptDialog {
    /// The dialog for `request` (anything but a notice), focused.
    pub fn new(request: &AskpassRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = &request.host;
        let (title, description, placeholder): (String, String, &str) = match &request.prompt {
            Prompt::Password { user, host: address } => {
                (format!("Sign in to {host}"), format!("Password for {user}@{address}"), "Password")
            }
            Prompt::Passphrase { key } => {
                let key = key.as_deref().map(|k| PathDisplay::user().tilde(k).into_owned());
                let of = key.map_or_else(|| "your key".to_owned(), |k| format!("the key {k}"));
                ("Unlock key".into(), format!("Enter the passphrase of {of} to connect to {host}."), "Passphrase")
            }
            Prompt::Other { text } => (format!("Sign in to {host}"), text.clone(), "Answer"),
            Prompt::HostKey(key) => {
                let shown = if key.host.is_empty() { host } else { &key.host };
                let body = format!(
                    "This is the first connection to {shown}. Trust it only if the fingerprint matches the one the \
                     server shows."
                );
                ("Trust this host?".into(), body, "")
            }
            Prompt::Confirm { text } | Prompt::Notice { text } => ("Confirm".into(), text.clone(), ""),
        };
        let focus = cx.focus_handle();
        let (ask, sub) = match &request.prompt {
            Prompt::Password { .. } | Prompt::Passphrase { .. } | Prompt::Other { .. } => {
                let input = cx.new(|cx| TextInput::new(cx).masked(true).placeholder(placeholder));
                let sub = cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Submit | InputEvent::SubmitStrong => this.submit(cx),
                    InputEvent::Cancel => cx.emit(PromptEvent::Cancel),
                    _ => {}
                });
                input.read(cx).focus(window);
                (Ask::Secret { input, remember: request.remember.then_some(true) }, Some(sub))
            }
            Prompt::HostKey(key) => (Ask::HostKey(key.clone()), None),
            Prompt::Confirm { .. } | Prompt::Notice { .. } => (Ask::YesNo, None),
        };
        if sub.is_none() {
            focus.focus(window);
        }
        Self {
            title: title.into(),
            description: description.into(),
            rejected: rejected_line(&request.prompt, request.rejected).map(Into::into),
            ask,
            focus,
            _sub: sub,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let event = match &self.ask {
            Ask::Secret { input, remember } => PromptEvent::Answer {
                secret: Zeroizing::new(input.read(cx).value().to_owned()),
                remember: remember.unwrap_or(false),
            },
            Ask::HostKey(_) | Ask::YesNo => PromptEvent::Yes,
        };
        cx.emit(event);
    }

    /// Keys while no input has the keyboard: host keys, yes/no, or a secret
    /// dialog after a click elsewhere in it.
    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = ev.keystroke.modifiers;
        let secret = matches!(self.ask, Ask::Secret { .. });
        match ev.keystroke.key.as_str() {
            "enter" if secret || m.control || m.platform => self.submit(cx),
            "enter" | "escape" => cx.emit(PromptEvent::Cancel),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The masked input, the rejection and the "remember" switch.
    fn secret_body(&self, input: &Entity<TextInput>, remember: Option<bool>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let this = cx.entity().downgrade();
        let remember = remember.map(|on| {
            let switch = Switch::new("askpass-remember", on).on_toggle(move |on, window, cx| {
                this.update(cx, |this, cx| {
                    if let Ask::Secret { input, remember } = &mut this.ask {
                        *remember = Some(on);
                        input.read(cx).focus(window);
                    }
                    cx.notify();
                })
                .ok();
            });
            div()
                .flex()
                .items_center()
                .gap(space::S2_5)
                .text_size(t.text_sm())
                .child(switch)
                .child("Remember in the system keychain")
        });
        div().flex().flex_col().gap(space::S3).child(input.clone()).children(remember).into_any_element()
    }

    /// The host, key type and fingerprint, or ssh's own words when they
    /// couldn't be read from them.
    fn host_key_body(key: &HostKey, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let ui = *t.ui();
        let mono = |text: String| div().font_family(t.mono_font.clone()).text_size(t.text_sm()).child(text);
        if key.fingerprint.is_empty() {
            return mono(key.text.clone()).text_color(ui.muted_foreground).into_any_element();
        }
        let row = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(space::S3)
                .child(div().w(px(84.)).flex_none().text_size(t.text_sm()).text_color(ui.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().child(value))
        };
        let fingerprint = key.fingerprint.clone();
        let copy = Button::new("askpass-copy-fingerprint")
            .icon(IconName::Copy)
            .size(ButtonSize::Icon)
            .variant(ButtonVariant::Ghost)
            .tooltip("Copy fingerprint")
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(fingerprint.clone())));
        let fingerprint = div()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .child(mono(key.fingerprint.clone()).min_w_0().font_weight(FontWeight::MEDIUM))
            .child(copy);
        div()
            .flex()
            .flex_col()
            .gap(space::S2)
            .p(space::S3)
            .rounded(t.radius_lg())
            .border_1()
            .border_color(ui.border)
            .children((!key.host.is_empty()).then(|| row("Host", mono(key.host.clone()).into_any_element())))
            .children(
                (!key.key_type.is_empty()).then(|| row("Key type", mono(key.key_type.clone()).into_any_element())),
            )
            .child(row("Fingerprint", fingerprint.into_any_element()))
            .into_any_element()
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (no, yes, variant) = match &self.ask {
            Ask::Secret { .. } => ("Cancel", "Continue", ButtonVariant::Primary),
            Ask::HostKey(_) => ("Cancel", "Trust", ButtonVariant::Primary),
            Ask::YesNo => ("No", "Yes", ButtonVariant::Primary),
        };
        vec![
            Button::new("askpass-cancel")
                .label(no)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEvent::Cancel)))
                .into_any_element(),
            Button::new("askpass-ok")
                .label(yes)
                .variant(variant)
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                .into_any_element(),
        ]
    }
}

/// Says why the user is asked again: the answer given last time (by the
/// keychain or by them) was refused.
fn rejected_line(prompt: &Prompt, rejected: Option<AnsweredBy>) -> Option<String> {
    let what = match prompt {
        Prompt::Password { .. } => "password",
        Prompt::Passphrase { .. } => "passphrase",
        Prompt::Other { .. } => "answer",
        Prompt::HostKey(_) | Prompt::Confirm { .. } | Prompt::Notice { .. } => return None,
    };
    Some(match rejected? {
        AnsweredBy::Store => format!("The saved {what} was not accepted."),
        AnsweredBy::User => format!("That {what} was not accepted. Try again."),
    })
}

impl Render for PromptDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let body = match &self.ask {
            Ask::Secret { input, remember } => self.secret_body(&input.clone(), *remember, cx),
            Ask::HostKey(key) => Self::host_key_body(&key.clone(), cx),
            Ask::YesNo => div().into_any_element(),
        };
        let rejected = self.rejected.clone().map(|line| {
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .text_size(t.text_sm())
                .text_color(ui.destructive)
                .child(Icon::new(IconName::CircleAlert).size(IconSize::Small).color(ui.destructive))
                .child(line)
        });
        let hint = match &self.ask {
            Ask::Secret { .. } => key_hints([("enter", "continue"), ("escape", "cancel")], cx),
            Ask::HostKey(_) | Ask::YesNo => {
                let yes = if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" };
                let label = if matches!(self.ask, Ask::HostKey(_)) { "trust" } else { "yes" };
                key_hints([(yes, label), ("escape", "cancel")], cx)
            }
        };
        let buttons = self.buttons(cx);
        Modal::new("askpass").width(px(460.)).child(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .child(modal_header(self.title.clone(), Some(self.description.clone()), cx))
                .child(div().flex().flex_col().gap(space::S3).px(px(24.)).pt(px(8.)).children(rejected).child(body))
                .child(modal_footer(buttons, Some(hint.into_any_element()), cx))
                .text_color(ui.popover_foreground),
        )
    }
}
