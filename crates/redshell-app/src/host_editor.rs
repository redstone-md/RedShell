//! The dialog that adds or edits an SSH host. It only collects the form:
//! checking and saving go through [`ssh_hosts`](crate::ssh_hosts).
//!
//! The host's password lives in the system keychain, not in the form: the
//! editor shows whether one is saved, and a new one (or its removal) is
//! applied on Save, so Cancel changes nothing.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    PathPromptOptions, ScrollHandle, SharedString, Subscription, Window, div, point, px,
};
use redshell_core::settings::{MultiplexerKind, SshHost};
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, IconName, InputEvent, Menu, MenuEntry, Modal, Select, SelectOption, Switch,
    TextInput, ThemeExt, key_hints, modal_footer, modal_header, section_label, setting_row, space,
};

use redshell_app::secrets::Secrets;
use zeroize::Zeroizing;

use crate::forward_list::ForwardList;
use crate::ssh_hosts::{self, Field, HostBook, HostError, HostForm, PasswordChange, Place, Source};
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq)]
pub enum HostEditorEvent {
    Close,
    /// The host was saved under `name`, and `then` is what to do with it.
    Saved {
        name: String,
        then: AfterSave,
    },
    /// Asks to delete the saved host `name`; `reset` when that hands it
    /// back to its `~/.ssh/config` entry.
    Remove {
        name: String,
        reset: bool,
    },
}

/// What the editor asks for once the host is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterSave {
    Nothing,
    Connect,
    /// Install the user's public key on the host.
    InstallKey,
}

/// One row of the form.
enum Row {
    Section(&'static str),
    Input(Field),
    Password,
    InstallKey,
    ForwardAgent,
    Multiplexer,
    Forwards,
}

/// The form, top to bottom.
const LAYOUT: [Row; 21] = [
    Row::Section("Connection"),
    Row::Input(Field::Name),
    Row::Input(Field::Address),
    Row::Input(Field::Port),
    Row::Input(Field::User),
    Row::Input(Field::JumpHost),
    Row::Section("Authentication"),
    Row::Input(Field::KeyFile),
    Row::Password,
    Row::InstallKey,
    Row::ForwardAgent,
    Row::Section("Organize"),
    Row::Input(Field::Group),
    Row::Input(Field::Tags),
    Row::Section("Session"),
    Row::Multiplexer,
    Row::Input(Field::AttachSession),
    Row::Input(Field::StartupCommand),
    Row::Input(Field::ExtraArgs),
    Row::Section("Port forwarding"),
    Row::Forwards,
];

/// The host's password, as the Authentication section shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasswordRow {
    /// Asking the keychain.
    Checking,
    /// There is no keychain to save it in.
    Unavailable,
    Saved,
    /// A password is being typed, to save or (`replaces`) to replace the
    /// saved one. Left empty it changes nothing.
    Typing {
        replaces: bool,
    },
    /// The saved password goes on Save.
    Removing,
}

impl PasswordRow {
    /// What the keychain holds for host `name`. Blocking.
    fn of(secrets: &Secrets, name: &str) -> Self {
        if !secrets.persistent() {
            Self::Unavailable
        } else if !name.is_empty() && secrets.has_password(name) {
            Self::Saved
        } else {
            Self::Typing { replaces: false }
        }
    }
}

pub struct HostEditor {
    book: HostBook,
    source: Source,
    /// One input per text field, in [`Field::ALL`] order.
    inputs: Vec<(Field, Entity<TextInput>)>,
    multiplexer: Option<MultiplexerKind>,
    forward_agent: bool,
    forwards: Entity<ForwardList>,
    password: Entity<TextInput>,
    password_row: PasswordRow,
    errors: Vec<HostError>,
    /// Set by the first save attempt; the errors then follow every edit.
    checked: bool,
    focus: FocusHandle,
    group_menu: Option<(Entity<Menu>, Subscription)>,
    /// Scrolls the form, which is taller than small windows.
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<HostEditorEvent> for HostEditor {}

impl Focusable for HostEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input(Field::Name).focus_handle(cx)
    }
}

/// Width of the column of inputs.
const CONTROL_WIDTH: f32 = 300.;

impl HostEditor {
    pub fn new(book: HostBook, source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = book.host(&source);
        let form = HostForm::from_host(&host);
        let alias = book.alias(&host.name).cloned().unwrap_or_default();
        let mut subs = Vec::new();
        let inputs: Vec<_> = Field::ALL
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(cx).placeholder(placeholder(field, &alias));
                    input.set_value(form.get(field), cx);
                    input
                });
                subs.push(cx.subscribe_in(&input, window, Self::on_input));
                (field, input)
            })
            .collect();
        inputs[0].1.read(cx).focus(window);
        let password = cx.new(|cx| TextInput::new(cx).masked(true).placeholder("Password"));
        subs.push(cx.subscribe_in(&password, window, Self::on_password_input));
        Self::check_password(host.name, cx);
        let focus = cx.focus_handle();
        let forwards = cx.new(|cx| ForwardList::new(form.forwards.clone(), focus.clone(), window, cx));
        Self {
            book,
            source,
            inputs,
            multiplexer: form.multiplexer,
            forward_agent: form.forward_agent,
            forwards,
            password,
            password_row: PasswordRow::Checking,
            errors: Vec::new(),
            checked: false,
            focus,
            group_menu: None,
            scroll: ScrollHandle::new(),
            _subs: subs,
        }
    }

    /// Finds out, off the UI thread, whether host `name` has a saved password.
    fn check_password(name: String, cx: &mut Context<Self>) {
        let secrets = cx.global::<AppState>().secrets.clone();
        let check = cx.background_spawn(async move { PasswordRow::of(&secrets, &name) });
        cx.spawn(async move |this, cx| {
            let row = check.await;
            this.update(cx, |this, cx| {
                this.password_row = row;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn input(&self, field: Field) -> &Entity<TextInput> {
        &self.inputs[field as usize].1
    }

    /// Focuses the input of `field` and scrolls it into view.
    fn focus_field(&self, field: Field, window: &mut Window, cx: &App) {
        self.input(field).read(cx).focus(window);
        self.scroll_to(&Row::Input(field));
    }

    /// Scrolls the first row like `row` into view.
    fn scroll_to(&self, row: &Row) {
        let same = |other: &Row| match (row, other) {
            (Row::Input(a), Row::Input(b)) => a == b,
            _ => std::mem::discriminant(row) == std::mem::discriminant(other),
        };
        if let Some(at) = LAYOUT.iter().position(same) {
            self.scroll.scroll_to_item(at);
        }
    }

    fn form(&self, cx: &App) -> HostForm {
        let mut form = HostForm::default();
        form.multiplexer = self.multiplexer;
        form.forward_agent = self.forward_agent;
        form.forwards = self.forwards.read(cx).forwards().to_vec();
        for (field, input) in &self.inputs {
            form.set(*field, input.read(cx).value());
        }
        form
    }

    fn on_input(&mut self, input: &Entity<TextInput>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Submit => self.save(AfterSave::Nothing, window, cx),
            InputEvent::SubmitStrong => self.save(AfterSave::Connect, window, cx),
            InputEvent::Cancel => cx.emit(HostEditorEvent::Close),
            InputEvent::Tab | InputEvent::BackTab => {
                let at = self.inputs.iter().position(|(_, i)| i == input).unwrap_or_default();
                let len = self.inputs.len();
                let next = if *ev == InputEvent::Tab { (at + 1) % len } else { (at + len - 1) % len };
                // The password input sits between the key file and the group.
                let password = matches!(self.password_row, PasswordRow::Typing { .. })
                    && matches!(
                        (ev, self.inputs[at].0),
                        (InputEvent::Tab, Field::KeyFile) | (InputEvent::BackTab, Field::Group)
                    );
                if password {
                    self.password.read(cx).focus(window);
                } else {
                    self.focus_field(self.inputs[next].0, window, cx);
                }
            }
            InputEvent::Changed(_) if self.checked => {
                self.errors = self.book.check(&self.source, &self.form(cx)).err().unwrap_or_default();
                cx.notify();
            }
            InputEvent::Changed(_) | InputEvent::Up | InputEvent::Down => {}
        }
    }

    fn on_password_input(
        &mut self,
        _: &Entity<TextInput>,
        ev: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            InputEvent::Submit => self.save(AfterSave::Nothing, window, cx),
            InputEvent::SubmitStrong => self.save(AfterSave::Connect, window, cx),
            InputEvent::Cancel => cx.emit(HostEditorEvent::Close),
            InputEvent::Tab => self.focus_field(Field::Group, window, cx),
            InputEvent::BackTab => self.focus_field(Field::KeyFile, window, cx),
            InputEvent::Changed(_) | InputEvent::Up | InputEvent::Down => {}
        }
    }

    /// Moves the password row to `row`; typing a password focuses its input.
    fn set_password_row(&mut self, row: PasswordRow, window: &mut Window, cx: &mut Context<Self>) {
        self.password_row = row;
        self.password.update(cx, |input, cx| input.set_value("", cx));
        if matches!(row, PasswordRow::Typing { .. }) {
            self.password.read(cx).focus(window);
        }
        cx.notify();
    }

    /// What saving does to the keychain.
    fn password_change(&self, cx: &App) -> PasswordChange {
        let typed = self.password.read(cx).value();
        match self.password_row {
            PasswordRow::Typing { .. } if !typed.is_empty() => PasswordChange::Set(Zeroizing::new(typed.to_owned())),
            PasswordRow::Removing => PasswordChange::Remove,
            _ => PasswordChange::Keep,
        }
    }

    /// Escape and Enter when no input has the keyboard.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(HostEditorEvent::Close),
            "enter" => self.save(AfterSave::Nothing, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Saves the host, or shows what is wrong and focuses the first such field.
    fn save(&mut self, then: AfterSave, window: &mut Window, cx: &mut Context<Self>) {
        let (form, password) = (self.form(cx), self.password_change(cx));
        match ssh_hosts::save(cx, &self.book, &self.source, &form, password) {
            Ok(name) => cx.emit(HostEditorEvent::Saved { name, then }),
            Err(errors) => {
                self.forwards.update(cx, |list, cx| list.show_errors(errors.clone(), window, cx));
                match errors.first().map(|e| e.place()) {
                    Some(Place::Field(field)) => self.focus_field(field, window, cx),
                    Some(Place::Forward(..)) => self.scroll_to(&Row::Forwards),
                    None => {}
                }
                self.errors = errors;
                self.checked = true;
                cx.notify();
            }
        }
    }

    fn browse_key_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use key".into()),
        });
        let input = self.input(Field::KeyFile).clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                input.update(cx, |input, cx| input.set_value(path.display().to_string(), cx)).ok();
            }
        })
        .detach();
    }

    /// The menu of the groups other hosts are in, below the group input.
    fn open_group_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input(Field::Group).clone();
        let current = input.read(cx).value().trim().to_owned();
        let groups = self.book.groups();
        let menu = Menu::build(window, cx, |menu| {
            groups.into_iter().fold(menu.offset(point(px(0.), px(40.))), |menu, group| {
                let (input, checked) = (input.clone(), group == current);
                menu.entry(
                    MenuEntry::new(group.clone(), move |window, cx| {
                        input.update(cx, |input, cx| input.set_value(group.clone(), cx));
                        input.read(cx).focus(window);
                    })
                    .checked(checked),
                )
            })
        });
        let sub = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.group_menu = None;
            cx.notify();
        });
        self.group_menu = Some((menu, sub));
        cx.notify();
    }

    fn render_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Section(label) => section_label(*label, cx).into_any_element(),
            Row::Input(field) => self.field_row(*field, cx),
            Row::Password => self.password_row(cx),
            Row::InstallKey => self.install_key_row(cx),
            Row::ForwardAgent => self.forward_agent_row(cx),
            Row::Multiplexer => self.multiplexer_row(cx),
            Row::Forwards => div().pb(space::S2).child(self.forwards.clone()).into_any_element(),
        }
    }

    /// A labelled input with its error (if any) underneath. The key file
    /// has a Browse button, and the group a menu of the existing groups.
    fn field_row(&self, field: Field, cx: &mut Context<Self>) -> AnyElement {
        let trailing = match field {
            Field::KeyFile => Some(
                Button::new("host-browse")
                    .label("Browse…")
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(|this, _, _, cx| this.browse_key_file(cx)))
                    .into_any_element(),
            ),
            Field::Group => self.groups_button(cx),
            _ => None,
        };
        let t = cx.theme();
        let error = self.errors.iter().find(|e| e.place() == Place::Field(field)).map(|e| e.message());
        let menu = self.group_menu.as_ref().filter(|_| field == Field::Group).map(|(menu, _)| menu.clone());
        let input = div()
            .flex()
            .gap(space::S1_5)
            .children(menu)
            .child(div().flex_1().min_w_0().child(self.input(field).clone()));
        let control = div()
            .flex()
            .flex_col()
            .gap(space::S1)
            .w(px(CONTROL_WIDTH))
            .child(input.children(trailing))
            .children(error.map(|e| div().text_size(t.text_xs()).text_color(t.ui().destructive).child(e)));
        let (label, description) = label(field);
        setting_row(label, description, control, cx)
    }

    /// Opens the menu of existing groups, when there are any. While the
    /// menu is open, a click on the button only closes it.
    fn groups_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.group_menu.is_some();
        (!self.book.groups().is_empty()).then(|| {
            Button::new("host-groups")
                .icon(IconName::ChevronDown)
                .variant(ButtonVariant::Ghost)
                .selected(open)
                .when(!open, |b| {
                    b.tooltip("Existing groups")
                        .on_click(cx.listener(|this, _, window, cx| this.open_group_menu(window, cx)))
                })
                .into_any_element()
        })
    }

    /// "Saved in keychain" with Change and Remove, or the input for a new
    /// password; nothing to do without a keychain.
    fn password_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str, variant, row: PasswordRow| {
            Button::new(id)
                .label(label)
                .variant(variant)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(move |this, _, window, cx| this.set_password_row(row, window, cx)))
                .into_any_element()
        };
        let t = cx.theme();
        let muted =
            |text: &'static str| div().flex_1().text_size(t.text_sm()).text_color(t.ui().muted_foreground).child(text);
        let (description, control): (Option<&str>, AnyElement) = match self.password_row {
            PasswordRow::Checking => (None, muted("Checking the keychain…").into_any_element()),
            PasswordRow::Unavailable => {
                (Some("No system keychain to save it in"), muted("Keychain unavailable").into_any_element())
            }
            PasswordRow::Saved => (
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .child(div().flex_1().text_size(t.text_sm()).child("Saved in keychain"))
                    .child(button(
                        "host-password-change",
                        "Change",
                        ButtonVariant::Outline,
                        PasswordRow::Typing { replaces: true },
                    ))
                    .child(button(
                        "host-password-remove",
                        "Remove",
                        ButtonVariant::GhostDestructive,
                        PasswordRow::Removing,
                    ))
                    .into_any_element(),
            ),
            PasswordRow::Typing { replaces } => (
                Some(if replaces { "Replaces the saved one" } else { "Kept in the system keychain" }),
                div()
                    .flex()
                    .gap(space::S1_5)
                    .child(div().flex_1().min_w_0().child(self.password.clone()))
                    .when(replaces, |d| {
                        d.child(button("host-password-keep", "Keep", ButtonVariant::Ghost, PasswordRow::Saved))
                    })
                    .into_any_element(),
            ),
            PasswordRow::Removing => (
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .child(muted("Removed when you save"))
                    .child(button("host-password-undo", "Undo", ButtonVariant::Ghost, PasswordRow::Saved))
                    .into_any_element(),
            ),
        };
        setting_row("Password", description, div().w(px(CONTROL_WIDTH)).child(control), cx)
    }

    /// Saves the host, then installs the user's public key on it.
    fn install_key_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("host-install-key")
            .label("Save & Install Key…")
            .icon(IconName::KeyRound)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Sm)
            .on_click(cx.listener(|this, _, window, cx| this.save(AfterSave::InstallKey, window, cx)));
        let description = Some("Adds your public key to its authorized_keys");
        setting_row("Install key on server", description, button, cx)
    }

    fn forward_agent_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let switch = Switch::new("host-forward-agent", self.forward_agent).on_toggle(move |on, _, cx| {
            this.update(cx, |this, cx| {
                this.forward_agent = on;
                cx.notify();
            })
            .ok();
        });
        setting_row("Forward agent", Some("The host can sign in elsewhere with your local keys"), switch, cx)
    }

    fn multiplexer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let options = vec![
            SelectOption::new("default", "Default"),
            SelectOption::new("tmux", "tmux"),
            SelectOption::new("screen", "GNU screen"),
        ];
        let selected = match self.multiplexer {
            None => "default",
            Some(MultiplexerKind::Tmux) => "tmux",
            Some(MultiplexerKind::Screen) => "screen",
        };
        let this = cx.entity().downgrade();
        let select = Select::new("host-mux", options, selected).on_select(move |value, _, cx| {
            let kind = match value.as_ref() {
                "tmux" => Some(MultiplexerKind::Tmux),
                "screen" => Some(MultiplexerKind::Screen),
                _ => None,
            };
            this.update(cx, |this, cx| {
                this.multiplexer = kind;
                cx.notify();
            })
            .ok();
        });
        setting_row("Multiplexer", Some("Whose sessions the session manager lists here"), select, cx)
    }

    /// What the dialog is about, under its title.
    fn description(&self) -> Option<SharedString> {
        match &self.source {
            Source::Imported(_) => {
                Some("From ~/.ssh/config. Your changes are kept in RedShell, the file stays as it is.".into())
            }
            Source::Saved(name) if self.book.alias(name).is_some() => {
                Some("Named after a ~/.ssh/config alias: empty fields come from the file.".into())
            }
            Source::Saved(_) | Source::New => None,
        }
    }

    /// Delete…, or Reset for a host that overrides a `~/.ssh/config` alias;
    /// nothing for a new host or one only in the file.
    fn remove_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let Source::Saved(name) = &self.source else { return None };
        let reset = self.book.alias(name).is_some();
        let name = name.clone();
        Some(
            Button::new("host-remove")
                .label(if reset { "Reset to ~/.ssh/config" } else { "Delete…" })
                .variant(ButtonVariant::GhostDestructive)
                .size(ButtonSize::Sm)
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(HostEditorEvent::Remove { name: name.clone(), reset })),
                ),
        )
    }
}

impl Render for HostEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.source == Source::New { "New SSH host" } else { "Edit SSH host" };
        let rows: Vec<_> = LAYOUT.iter().map(|row| self.render_row(row, cx)).collect();
        let save = |id: &'static str, label: &'static str, variant, then| {
            Button::new(id)
                .label(label)
                .variant(variant)
                .on_click(cx.listener(move |this, _, window, cx| this.save(then, window, cx)))
                .into_any_element()
        };
        let buttons = vec![
            Button::new("host-cancel")
                .label("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(HostEditorEvent::Close)))
                .into_any_element(),
            save("host-save-connect", "Save & Connect", ButtonVariant::Outline, AfterSave::Connect),
            save("host-save", "Save", ButtonVariant::Primary, AfterSave::Nothing),
        ];
        let hint = match self.remove_button(cx) {
            Some(button) => div().flex().child(button).into_any_element(),
            None => key_hints([("enter", "save"), ("tab", "next field")], cx).into_any_element(),
        };
        let close = cx.entity().downgrade();
        Modal::new("host-editor")
            .width(px(640.))
            .on_backdrop_click(move |_, cx| {
                close.update(cx, |_, cx| cx.emit(HostEditorEvent::Close)).ok();
            })
            .child(
                div()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(modal_header(title, self.description(), cx))
                    .child(
                        div()
                            .id("host-editor-body")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(24.))
                            .children(rows),
                    )
                    .child(modal_footer(buttons, Some(hint), cx)),
            )
    }
}

/// A field's label and, where the field needs one, a short description.
fn label(field: Field) -> (&'static str, Option<&'static str>) {
    match field {
        Field::Name => ("Name", None),
        Field::Address => ("Address", None),
        Field::Port => ("Port", None),
        Field::User => ("User", None),
        Field::JumpHost => ("Jump host", Some("Connect through this host first")),
        Field::KeyFile => ("Key file", None),
        Field::Group => ("Group", Some("The folder it is listed under")),
        Field::Tags => ("Tags", Some("Separated by commas")),
        Field::AttachSession => ("Attach session", Some("Joined, or started, on connect")),
        Field::StartupCommand => ("Startup command", Some("Run after login, before the shell or session")),
        Field::ExtraArgs => ("Extra ssh arguments", None),
    }
}

/// Example text of an empty field; a host named after a `~/.ssh/config`
/// alias shows the values it gets from the file instead.
fn placeholder(field: Field, alias: &SshHost) -> String {
    let from_file = match field {
        Field::Address => Some(alias.host.clone()).filter(|h| !h.is_empty()),
        Field::Port => alias.port.map(|p| p.to_string()),
        Field::User => alias.user.clone(),
        _ => None,
    };
    if let Some(value) = from_file {
        return value;
    }
    let example = match field {
        Field::Name => "web-1",
        Field::Address => "example.com or 10.0.0.5",
        Field::Port => "22",
        // ssh's default: the user name on this computer.
        Field::User => return std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default(),
        Field::JumpHost => "user@bastion",
        Field::KeyFile => "~/.ssh/id_ed25519",
        Field::Group => "Production",
        Field::Tags => "eu, database",
        Field::AttachSession => "main",
        Field::StartupCommand => "cd /srv/app",
        Field::ExtraArgs => "-o ServerAliveCountMax=3",
    };
    example.to_owned()
}
