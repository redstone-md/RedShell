//! Signing in to a RedShell server, the server giving this computer a
//! device token: with a name and password, or by pairing, where a browser
//! that is signed in already approves a short code this computer shows (so
//! it never sees a password, and passkey-only accounts work).
//!
//! The dialogs work the server list through [`Servers`] and say when they
//! are done; failures stay in the dialog, worded for the user.

use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString, Subscription,
    Task, Window, div, px,
};
use redshell_app::remote::{Api, ApiFailure, device_name, platform, runtime};
use redshell_protocol::{ErrorCode, PairRequest, PairStarted, PairStatus};
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, Modal, TextInput, ThemeExt, key_hints,
    modal_footer, modal_header, space,
};
use zeroize::Zeroizing;

use crate::servers::Servers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogEvent {
    /// Signed in.
    Done,
    /// Sign in with the browser instead.
    Pair,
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
                        .children(error)
                        .child(
                            div().child(
                                Button::new("sign-in-browser")
                                    .label("Sign in with the browser instead")
                                    .size(ButtonSize::Sm)
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Pair))),
                            ),
                        ),
                )
                .child(modal_footer(buttons, Some(hint.into_any_element()), cx)),
        )
    }
}

/// How often a waiting pairing request is asked about.
const PAIRING_POLL: Duration = Duration::from_secs(2);

/// Where the pairing request is.
enum Pairing {
    Starting,
    /// The code is shown; `trouble` says the server could not be asked lately.
    Waiting {
        code: SharedString,
        trouble: Option<String>,
    },
    /// Rejected, expired or failed: what to tell, and "Try again".
    Over(String),
}

/// Pairing with the browser: shows the code to type on the server's
/// pairing page, which it opens, and waits for the answer.
pub struct PairDialog {
    server: String,
    title: SharedString,
    focus: FocusHandle,
    pairing: Pairing,
    _task: Option<Task<()>>,
}

impl EventEmitter<DialogEvent> for PairDialog {}

impl Focusable for PairDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PairDialog {
    pub fn new(server: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = Servers::get(server, cx).map(|s| s.name.clone()).unwrap_or_default();
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            server: server.to_owned(),
            title: format!("Sign in to {name} with the browser").into(),
            focus,
            pairing: Pairing::Starting,
            _task: None,
        };
        this.start(cx);
        this
    }

    /// Asks the server for a request, opens its pairing page and polls.
    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(url) = Servers::get(&self.server, cx).and_then(|s| s.url().cloned()) else { return };
        self.pairing = Pairing::Starting;
        let (page, api) = (url.pair_page(), Api::new(url, None));
        let key = self.server.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let request = PairRequest { device_name: device_name(), platform: Some(platform().to_owned()) };
            let starting = {
                let api = api.clone();
                runtime::spawn(async move { api.start_pairing(&request).await })
            };
            let started = match starting.await {
                Ok(started) => started,
                Err(failure) => {
                    this.update(cx, |this, cx| this.over(sign_in_error(&failure), cx)).ok();
                    return;
                }
            };
            let shown = this.update(cx, |this, cx| {
                this.pairing = Pairing::Waiting { code: started.code.clone().into(), trouble: None };
                cx.open_url(page.as_str());
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            let token = loop {
                cx.background_executor().timer(PAIRING_POLL).await;
                match poll(&api, &started).await {
                    Ok(PairStatus::Pending) => {}
                    Ok(PairStatus::Approved { device_token, .. }) => break Zeroizing::new(device_token),
                    Ok(PairStatus::Rejected) => {
                        let told = "The request was turned down in the browser.".to_owned();
                        this.update(cx, |this, cx| this.over(told, cx)).ok();
                        return;
                    }
                    Err(ApiFailure::Refused(error)) if error.code == ErrorCode::NotFound => {
                        let told = "The code expired. Try again for a new one.".to_owned();
                        this.update(cx, |this, cx| this.over(told, cx)).ok();
                        return;
                    }
                    // The server or the network may be back by the next poll.
                    Err(failure) => {
                        let gone = this.update(cx, |this, cx| {
                            if let Pairing::Waiting { trouble, .. } = &mut this.pairing {
                                *trouble = Some(failure.to_string());
                            }
                            cx.notify();
                        });
                        if gone.is_err() {
                            return;
                        }
                    }
                }
            };
            this.update(cx, |_, cx| {
                Servers::signed_in(&key, token, cx);
                cx.emit(DialogEvent::Done);
            })
            .ok();
        }));
        cx.notify();
    }

    fn over(&mut self, told: String, cx: &mut Context<Self>) {
        self.pairing = Pairing::Over(told);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(DialogEvent::Cancel);
            cx.stop_propagation();
        }
    }
}

async fn poll(api: &Api, started: &PairStarted) -> Result<PairStatus, ApiFailure> {
    let (api, started) = (api.clone(), started.clone());
    runtime::spawn(async move { api.poll_pairing(&started).await }).await
}

impl Render for PairDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let muted = |text: String| div().text_size(t.text_sm()).text_color(ui.muted_foreground).child(text);
        let body = match &self.pairing {
            Pairing::Starting => muted("Asking the server for a code…".into()),
            Pairing::Waiting { code, trouble } => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(space::S3)
                .py(space::S3)
                .child(
                    div()
                        .font_family(t.mono_font.clone())
                        .text_size(px(36.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui.foreground)
                        .child(code.clone()),
                )
                .child(muted(match trouble {
                    Some(trouble) => format!("{trouble} Still waiting."),
                    None => "Waiting for you to approve it…".into(),
                })),
            Pairing::Over(told) => div()
                .flex()
                .items_center()
                .gap(space::S2)
                .text_size(t.text_sm())
                .text_color(ui.destructive)
                .child(Icon::new(IconName::CircleAlert).size(IconSize::Small).color(ui.destructive))
                .child(told.clone()),
        };
        let page = Servers::get(&self.server, cx).and_then(|s| s.url()).map(|url| url.pair_page());
        let again = match &self.pairing {
            Pairing::Over(_) => Button::new("pair-again")
                .label("Try again")
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                .into_any_element(),
            _ => Button::new("pair-open")
                .label("Open the page again")
                .variant(ButtonVariant::Outline)
                .disabled(page.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(page) = &page {
                        cx.open_url(page.as_str());
                    }
                })
                .into_any_element(),
        };
        let buttons = vec![
            Button::new("pair-cancel")
                .label("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Cancel)))
                .into_any_element(),
            again,
        ];
        let description = "Type this code on the server's pairing page, which opened in your browser, and approve.";
        Modal::new("server-pair").width(px(440.)).child(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .text_color(ui.popover_foreground)
                .child(modal_header(self.title.clone(), Some(description.into()), cx))
                .child(div().px(px(24.)).pt(px(8.)).pb(px(8.)).child(body))
                .child(modal_footer(buttons, Some(key_hints([("escape", "cancel")], cx).into_any_element()), cx)),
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
