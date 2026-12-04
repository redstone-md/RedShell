//! Signing in to a RedShell server: with a name and password, the server
//! giving this computer a device token.
//!
//! The dialog works the server list through [`Servers`] and says when it
//! is done; failures stay in the dialog, worded for the user.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Task, Window, div, px,
};
use redshell_app::remote::ApiFailure;
use redshell_protocol::ErrorCode;
use redshell_ui::{
    Button, ButtonVariant, Icon, IconName, IconSize, InputEvent, Modal, TextInput, ThemeExt, key_hints, modal_footer,
    modal_header, space,
};
use zeroize::Zeroizing;

use crate::servers::Servers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogEvent {
    /// Signed in.
    Done,
    Cancel,
}

/// The name-and-password sign-in of one server.
pub struct SignInDialog {
    server: String,
    title: SharedString,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    error: Option<SharedString>,
    signing_in: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl EventEmitter<DialogEvent> for SignInDialog {}

impl Focusable for SignInDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let empty = self.username.read(cx).value().is_empty();
        if empty { self.username.focus_handle(cx) } else { self.password.focus_handle(cx) }
    }
}

impl SignInDialog {
    pub fn new(server: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = Servers::get(server, cx).map(|s| s.name.clone()).unwrap_or_default();
        let username = cx.new(|cx| TextInput::new(cx).placeholder("Name"));
        let password = cx.new(|cx| TextInput::new(cx).masked(true).placeholder("Password"));
        let to_password =
            cx.subscribe_in(&username, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submit | InputEvent::Tab => this.password.read(cx).focus(window),
                InputEvent::Cancel => cx.emit(DialogEvent::Cancel),
                _ => {}
            });
        let submit = cx.subscribe_in(&password, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit | InputEvent::SubmitStrong => this.submit(cx),
            InputEvent::BackTab => this.username.read(cx).focus(window),
            InputEvent::Cancel => cx.emit(DialogEvent::Cancel),
            _ => {}
        });
        username.read(cx).focus(window);
        Self {
            server: server.to_owned(),
            title: format!("Sign in to {name}").into(),
            username,
            password,
            error: None,
            signing_in: None,
            _subs: [to_password, submit],
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let username = self.username.read(cx).value().trim().to_owned();
        let password = Zeroizing::new(self.password.read(cx).value().to_owned());
        if username.is_empty() || password.is_empty() || self.signing_in.is_some() {
            return;
        }
        self.error = None;
        let signing_in = Servers::sign_in(&self.server, username, password, cx);
        self.signing_in = Some(cx.spawn(async move |this, cx| {
            let result = signing_in.await;
            this.update(cx, |this, cx| {
                this.signing_in = None;
                match result {
                    Ok(()) => cx.emit(DialogEvent::Done),
                    Err(failure) => this.error = Some(sign_in_error(&failure).into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

/// What a failed sign-in tells the user.
fn sign_in_error(failure: &ApiFailure) -> String {
    match failure {
        ApiFailure::Refused(error) => match error.code {
            ErrorCode::InvalidCredentials => "Wrong name or password.".into(),
            ErrorCode::PasskeyRequired => {
                "This account signs in with passkeys only. Sign in with the browser instead.".into()
            }
            ErrorCode::RateLimited => match error.retry_after_secs {
                Some(secs) => format!("Too many attempts. Try again in {secs} s."),
                None => "Too many attempts. Try again later.".into(),
            },
            _ => error.message.clone(),
        },
        other => other.to_string(),
    }
}

impl Render for SignInDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let busy = self.signing_in.is_some();
        let error = self.error.clone().map(|line| {
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .text_size(t.text_sm())
                .text_color(ui.destructive)
                .child(Icon::new(IconName::CircleAlert).size(IconSize::Small).color(ui.destructive))
                .child(line)
        });
        let buttons = vec![
            Button::new("sign-in-cancel")
                .label("Cancel")
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Cancel)))
                .into_any_element(),
            Button::new("sign-in-ok")
                .label(if busy { "Signing in…" } else { "Sign in" })
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                .into_any_element(),
        ];
        let hint = key_hints([("enter", "sign in"), ("escape", "cancel")], cx);
        let description = "This computer gets its own sign-in, which you can revoke from the server's settings.";
        Modal::new("server-sign-in").width(px(440.)).child(
            div()
                .text_color(ui.popover_foreground)
                .child(modal_header(self.title.clone(), Some(description.into()), cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S3)
                        .px(px(24.))
                        .pt(px(8.))
                        .child(self.username.clone())
                        .child(self.password.clone())
                        .children(error),
                )
                .child(modal_footer(buttons, Some(hint.into_any_element()), cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use redshell_protocol::ApiError;

    use super::*;

    #[test]
    fn refusals_are_worded_for_the_user() {
        let refused = |code, retry_after_secs| {
            ApiFailure::Refused(ApiError { code, message: "server words".into(), retry_after_secs })
        };
        assert_eq!(sign_in_error(&refused(ErrorCode::InvalidCredentials, None)), "Wrong name or password.");
        assert!(sign_in_error(&refused(ErrorCode::PasskeyRequired, None)).contains("with the browser"));
        assert_eq!(sign_in_error(&refused(ErrorCode::RateLimited, Some(8))), "Too many attempts. Try again in 8 s.");
        assert_eq!(sign_in_error(&refused(ErrorCode::Forbidden, None)), "server words");
        assert!(sign_in_error(&ApiFailure::Unreachable("refused".into())).starts_with("Can't reach"));
    }
}
