//! The Servers page of the Settings panel: the RedShell servers this
//! computer opens sessions of, where each is, signing in and out, and
//! adding and removing them. Its sign-in dialogs open over the panel.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Subscription,
    Window, div, px,
};
use redshell_ui::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, IconName, InputEvent, StyledExt, TextInput, ThemeExt,
    section_label, space,
};

use crate::server_dialogs::{DialogEvent, PairDialog, SignInDialog};
use crate::servers::{Server, ServerState, Servers};

/// A toast the page asks the window for.
#[derive(Debug, Clone)]
pub struct Notice(pub String, pub Option<String>);

pub struct ServersPage {
    focus: FocusHandle,
    url: Entity<TextInput>,
    name: Entity<TextInput>,
    error: Option<SharedString>,
    /// The open dialog and the server it signs in to.
    dialog: Option<(Dialog, String, Subscription)>,
    _subs: [Subscription; 2],
}

impl EventEmitter<Notice> for ServersPage {}

/// The sign-in dialog open over the page.
enum Dialog {
    Password(Entity<SignInDialog>),
    Browser(Entity<PairDialog>),
}

impl ServersPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| TextInput::new(cx).placeholder("https://box.tailnet.ts.net"));
        let name = cx.new(|cx| TextInput::new(cx).placeholder("Name (optional)"));
        let on_input =
            |this: &mut Self, _: &Entity<TextInput>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>| {
                match ev {
                    InputEvent::Submit => this.add(window, cx),
                    InputEvent::Cancel => this.focus.focus(window),
                    InputEvent::Changed(_) if this.error.is_some() => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                }
            };
        let subs = [cx.subscribe_in(&url, window, on_input), cx.subscribe_in(&name, window, on_input)];
        // Signed-out servers may have come back, or gone, since they were looked at.
        let signed_out: Vec<String> =
            Servers::all(cx).iter().filter(|s| s.needs_sign_in()).map(|s| s.key.clone()).collect();
        for key in signed_out {
            Servers::check(&key, cx);
        }
        Self { focus: cx.focus_handle(), url, name, error: None, dialog: None, _subs: subs }
    }

    /// The open dialog, drawn over the whole panel.
    pub fn dialog(&self) -> Option<AnyElement> {
        self.dialog.as_ref().map(|(dialog, ..)| match dialog {
            Dialog::Password(d) => d.clone().into_any_element(),
            Dialog::Browser(d) => d.clone().into_any_element(),
        })
    }

    /// Where the keyboard goes while a dialog is open.
    pub fn dialog_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.dialog.as_ref().map(|(dialog, ..)| match dialog {
            Dialog::Password(d) => d.read(cx).focus_handle(cx),
            Dialog::Browser(d) => d.read(cx).focus_handle(cx),
        })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().to_owned();
        let name = self.name.read(cx).value().to_owned();
        match Servers::add(&name, &url, cx) {
            Ok(key) => {
                self.error = None;
                self.url.update(cx, |input, cx| input.set_value("", cx));
                self.name.update(cx, |input, cx| input.set_value("", cx));
                self.sign_in(&key, window, cx);
            }
            Err(why) => self.error = Some(why.into()),
        }
        cx.notify();
    }

    pub fn sign_in(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| SignInDialog::new(key, window, cx));
        let sub = cx.subscribe_in(&dialog, window, Self::on_dialog);
        self.dialog = Some((Dialog::Password(dialog), key.to_owned(), sub));
        cx.notify();
    }

    /// Pairs with server `key` from the browser.
    fn pair(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| PairDialog::new(key, window, cx));
        let sub = cx.subscribe_in(&dialog, window, Self::on_dialog);
        self.dialog = Some((Dialog::Browser(dialog), key.to_owned(), sub));
        cx.notify();
    }

    fn on_dialog<D>(&mut self, _: &Entity<D>, ev: &DialogEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            DialogEvent::Done | DialogEvent::Cancel => self.close_dialog(window, cx),
            DialogEvent::Pair => {
                let Some((_, key, _)) = self.dialog.take() else { return };
                self.pair(&key, window, cx);
            }
        }
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.focus.focus(window);
        cx.notify();
    }

    fn sign_out(&mut self, key: &str, cx: &mut Context<Self>) {
        let name = Servers::get(key, cx).map(|s| s.name.clone()).unwrap_or_default();
        let told = Servers::sign_out(key, cx);
        cx.spawn(async move |this, cx| {
            if !told.await {
                let detail = "It could not be told, so revoke this device in its settings.".to_owned();
                this.update(cx, |_, cx| cx.emit(Notice(format!("Signed out of {name} here"), Some(detail)))).ok();
            }
        })
        .detach();
    }

    /// One server: its name, address and state, and what can be done.
    fn server_row(&self, server: Row, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let Row { key, name, state, signed_in, needs_sign_in } = server;
        let variant = match &state {
            ServerState::Connected(_) => BadgeVariant::Success,
            ServerState::Refused(_)
            | ServerState::Unreachable(_)
            | ServerState::Mismatch { .. }
            | ServerState::SignedOut { revoked: true } => BadgeVariant::Destructive,
            _ => BadgeVariant::Secondary,
        };
        let button = |id: &str, label: &'static str| {
            Button::new(SharedString::from(format!("{id}-{key}"))).label(label).size(ButtonSize::Sm)
        };
        let sign_in = needs_sign_in.then(|| {
            let key = key.clone();
            button("server-sign-in", "Sign in…")
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(move |this, _, window, cx| this.sign_in(&key, window, cx)))
        });
        let sign_out = signed_in.then(|| {
            let key = key.clone();
            button("server-sign-out", "Sign out")
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(move |this, _, _, cx| this.sign_out(&key, cx)))
        });
        let remove = Button::new(SharedString::from(format!("server-remove-{key}")))
            .icon(IconName::Trash)
            .size(ButtonSize::Sm)
            .variant(ButtonVariant::Ghost)
            .tooltip("Remove")
            .on_click({
                let key = key.clone();
                move |_, _, cx| Servers::remove(&key, cx)
            });
        let muted = |text: String| div().text_size(t.text_xs()).text_color(ui.muted_foreground).child(text);
        div()
            .flex()
            .items_center()
            .gap(space::S3)
            .py(space::S3)
            .border_b_1()
            .border_color(ui.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(div().font_weight(FontWeight::MEDIUM).truncate_line().child(name))
                            .child(Badge::new(state.label()).variant(variant)),
                    )
                    .child(muted(key).truncate_line())
                    .children(state.detail().map(muted)),
            )
            .child(div().flex().items_center().gap(space::S1_5).children(sign_in).children(sign_out).child(remove))
            .into_any_element()
    }
}

/// What a row shows of a server.
struct Row {
    key: String,
    name: String,
    state: ServerState,
    signed_in: bool,
    needs_sign_in: bool,
}

impl Row {
    fn of(server: &Server) -> Self {
        Self {
            key: server.key.clone(),
            name: server.name.clone(),
            state: server.state.clone(),
            signed_in: server.signed_in(),
            needs_sign_in: server.needs_sign_in(),
        }
    }
}

impl Render for ServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let rows: Vec<Row> = Servers::all(cx).iter().map(Row::of).collect();
        let servers: Vec<AnyElement> = rows.into_iter().map(|row| self.server_row(row, cx)).collect();
        let empty = servers.is_empty().then(|| {
            div().py(space::S3).text_size(t.text_sm()).text_color(ui.muted_foreground).child("No servers yet.")
        });
        let error = self.error.clone().map(|e| div().text_size(t.text_xs()).text_color(ui.destructive).child(e));
        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .child(section_label("Servers", cx))
            .children(servers)
            .children(empty)
            .child(section_label("Add a server", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .pt(space::S2)
                    .child(div().flex_1().min_w_0().child(self.url.clone()))
                    .child(div().w(px(180.)).child(self.name.clone()))
                    .child(
                        Button::new("server-add")
                            .label("Add")
                            .icon(IconName::Plus)
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .child(div().pt(space::S1_5).children(error))
    }
}
