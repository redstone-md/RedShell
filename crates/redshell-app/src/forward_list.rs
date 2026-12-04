//! The host editor's port forwards: a compact list with one forward open
//! for editing at a time, inline. It holds the forwards as text
//! ([`ForwardForm`]); the host editor reads them on Save, and the checks are
//! those of [`ssh_hosts`](crate::ssh_hosts).
//!
//! In an open forward, Enter closes it (once it is valid) and Escape undoes
//! what was changed since it opened (a new one goes away again).

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, FocusHandle, SharedString, Subscription, Window, div, px};
use redshell_core::settings::{ForwardKind, ssh};
use redshell_ui::{
    Button, ButtonSize, ButtonVariant, IconName, InputEvent, Segmented, Switch, TextInput, ThemeExt, alpha, space,
};

use crate::ssh_hosts::{ForwardField, ForwardForm, HostError, Place, parse_forwards};

/// The forward open for editing.
struct Open {
    index: usize,
    /// What it was when it opened; `None` for one just added.
    before: Option<ForwardForm>,
}

pub struct ForwardList {
    forwards: Vec<ForwardForm>,
    open: Option<Open>,
    /// One input per field of the open forward, in [`ForwardField::ALL`] order.
    inputs: Vec<Entity<TextInput>>,
    /// The errors shown: set by a check, then following every edit.
    errors: Vec<HostError>,
    /// Gets the keyboard back when a forward closes.
    home: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ForwardList {
    /// The forwards `forwards`; `home` gets the keyboard when one closes.
    pub fn new(forwards: Vec<ForwardForm>, home: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let inputs =
            ForwardField::ALL
                .into_iter()
                .map(|field| {
                    let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder(field)));
                    subs.push(cx.subscribe_in(&input, window, move |this, _, ev, window, cx| {
                        this.on_input(field, ev, window, cx)
                    }));
                    input
                })
                .collect();
        Self { forwards, open: None, inputs, errors: Vec::new(), home, _subs: subs }
    }

    pub fn forwards(&self) -> &[ForwardForm] {
        &self.forwards
    }

    fn input(&self, field: ForwardField) -> &Entity<TextInput> {
        &self.inputs[field as usize]
    }

    /// Shows `errors` (the host editor's, of which this list shows the
    /// forwards') and opens the first faulty forward at its field.
    pub fn show_errors(&mut self, errors: Vec<HostError>, window: &mut Window, cx: &mut Context<Self>) {
        self.errors = errors;
        let first = self.errors.iter().find_map(|e| match e.place() {
            Place::Forward(index, field) => Some((index, field)),
            Place::Field(_) => None,
        });
        if let Some((index, field)) = first {
            if self.open.as_ref().is_none_or(|open| open.index != index) {
                self.open_forward(index, Some(self.forwards[index].clone()), cx);
            }
            self.input(field).read(cx).focus(window);
        }
        cx.notify();
    }

    /// The errors of the forwards as they are now.
    fn check(&self) -> Vec<HostError> {
        parse_forwards(&self.forwards).1
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close(window, cx) {
            return;
        }
        self.forwards.push(ForwardForm::default());
        self.open_forward(self.forwards.len() - 1, None, cx);
        self.input(ForwardField::BindPort).read(cx).focus(window);
    }

    fn edit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.close(window, cx) {
            self.open_forward(index, Some(self.forwards[index].clone()), cx);
            self.input(ForwardField::BindPort).read(cx).focus(window);
        }
    }

    /// Opens forward `index` and fills the inputs with it.
    fn open_forward(&mut self, index: usize, before: Option<ForwardForm>, cx: &mut Context<Self>) {
        self.open = Some(Open { index, before });
        let form = self.forwards[index].clone();
        for field in ForwardField::ALL {
            self.input(field).update(cx, |input, cx| input.set_value(form.get(field), cx));
        }
        cx.notify();
    }

    /// Closes the open forward if it is valid, else shows what is wrong;
    /// `true` when nothing is open any more.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.open.as_ref().map(|open| open.index) else { return true };
        let errors = self.check();
        if errors.iter().any(|e| matches!(e.place(), Place::Forward(i, _) if i == index)) {
            self.show_errors(errors, window, cx);
            return false;
        }
        self.errors = errors;
        self.open = None;
        self.home.focus(window);
        cx.notify();
        true
    }

    /// Undoes the changes to the open forward and closes it.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else { return };
        match open.before {
            Some(before) => self.forwards[open.index] = before,
            None => _ = self.forwards.remove(open.index),
        }
        self.refresh_errors();
        self.home.focus(window);
        cx.notify();
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.forwards.remove(index);
        self.open = match self.open.take() {
            Some(open) if open.index == index => {
                self.home.focus(window);
                None
            }
            Some(open) if open.index > index => Some(Open { index: open.index - 1, ..open }),
            open => open,
        };
        self.refresh_errors();
        cx.notify();
    }

    /// Changes the open forward with `f`.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ForwardForm)) {
        if let Some(open) = &self.open {
            f(&mut self.forwards[open.index]);
            self.refresh_errors();
            cx.notify();
        }
    }

    /// Errors once shown follow the edits.
    fn refresh_errors(&mut self) {
        if !self.errors.is_empty() {
            self.errors = self.check();
        }
    }

    fn on_input(&mut self, field: ForwardField, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed(value) => self.change(cx, |form| form.set(field, value.clone())),
            InputEvent::Submit | InputEvent::SubmitStrong => _ = self.close(window, cx),
            InputEvent::Cancel => self.cancel(window, cx),
            InputEvent::Tab | InputEvent::BackTab => {
                let kind = self.open.as_ref().map(|open| self.forwards[open.index].kind).unwrap_or_default();
                let fields: Vec<_> = ForwardField::ALL.into_iter().filter(|f| f.applies(kind)).collect();
                let at = fields.iter().position(|f| *f == field).unwrap_or_default();
                let len = fields.len();
                let next = if *ev == InputEvent::Tab { (at + 1) % len } else { (at + len - 1) % len };
                self.input(fields[next]).read(cx).focus(window);
            }
            InputEvent::Up | InputEvent::Down => {}
        }
    }

    /// A closed forward: its kind, what it says, and its buttons.
    fn render_row(&self, index: usize, form: &ForwardForm, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let ui = *t.ui();
        let forward = form.parse();
        let complete = ssh::forward_errors(std::slice::from_ref(&forward)).is_empty();
        let (title, detail) = match (&forward.label, complete) {
            (_, false) => ("Incomplete".to_owned(), None),
            (Some(label), true) => (label.clone(), Some(forward.route())),
            (None, true) => (forward.route(), None),
        };
        let detail = [detail, forward.auto_start.then(|| "starts with RedShell".to_owned())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let icon_button = |id: &'static str, icon, tip: &'static str, variant| {
            Button::new((id, index)).icon(icon).size(ButtonSize::Xs).variant(variant).tooltip(tip)
        };
        div()
            .flex()
            .items_center()
            .gap(space::S3)
            .py(space::S2)
            .border_b_1()
            .border_color(alpha(ui.border, 0.6))
            .child(kind_tag(form.kind, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().text_size(t.text_sm()).font_weight(gpui::FontWeight::MEDIUM).child(title))
                    .when(!detail.is_empty(), |d| {
                        d.child(div().text_size(t.text_xs()).text_color(ui.muted_foreground).child(detail))
                    }),
            )
            .child(
                icon_button("forward-edit", IconName::Pencil, "Edit", ButtonVariant::Ghost)
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(index, window, cx))),
            )
            .child(
                icon_button("forward-remove", IconName::Trash, "Remove", ButtonVariant::Ghost)
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(index, window, cx))),
            )
            .into_any_element()
    }

    /// The open forward: its kind, where it listens and leads, its label
    /// and whether it starts with RedShell.
    fn render_open(&self, index: usize, form: &ForwardForm, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let ui = *t.ui();
        let kinds = ForwardKind::ALL.map(|k| (kind_value(k).into(), k.label().into())).to_vec();
        let this = cx.entity().downgrade();
        let segmented = Segmented::new("forward-kind", kinds, kind_value(form.kind)).on_select(move |value, _, cx| {
            let kind = ForwardKind::ALL.into_iter().find(|k| kind_value(*k) == value.as_ref()).unwrap_or_default();
            this.update(cx, |this, cx| this.change(cx, |form| form.kind = kind)).ok();
        });
        let this = cx.entity().downgrade();
        let auto_start = Switch::new("forward-auto-start", form.auto_start).on_toggle(move |on, _, cx| {
            this.update(cx, |this, cx| this.change(cx, |form| form.auto_start = on)).ok();
        });
        let pair = |host: ForwardField, port: ForwardField| {
            div()
                .flex()
                .w_full()
                .gap(space::S1_5)
                .child(div().flex_1().min_w_0().child(self.input(host).clone()))
                .child(div().w(px(84.)).child(self.input(port).clone()))
        };
        let errors = |fields: &[ForwardField]| -> Vec<String> {
            self.errors
                .iter()
                .filter(|e| matches!(e.place(), Place::Forward(i, f) if i == index && fields.contains(&f)))
                .map(|e| e.message().to_owned())
                .collect()
        };
        let (listen, to) = match form.kind {
            ForwardKind::Remote => ("Listen on host", "Forward to"),
            ForwardKind::Local | ForwardKind::Dynamic => ("Listen on", "Forward to"),
        };
        let line =
            |label: &'static str, control: AnyElement, errors: Vec<String>| field_line(label, control, errors, cx);
        div()
            .flex()
            .flex_col()
            .gap(space::S2_5)
            .my(space::S2)
            .p(space::S3)
            .rounded(t.radius_md())
            .border_1()
            .border_color(ui.border)
            .child(line("Type", segmented.into_any_element(), Vec::new()))
            .child(div().text_size(t.text_xs()).text_color(ui.muted_foreground).child(explanation(form.kind)))
            .child(line(
                listen,
                pair(ForwardField::BindAddress, ForwardField::BindPort).into_any_element(),
                errors(&[ForwardField::BindAddress, ForwardField::BindPort]),
            ))
            .when(form.kind != ForwardKind::Dynamic, |d| {
                d.child(line(
                    to,
                    pair(ForwardField::TargetHost, ForwardField::TargetPort).into_any_element(),
                    errors(&[ForwardField::TargetHost, ForwardField::TargetPort]),
                ))
            })
            .child(line(
                "Label",
                div().w_full().child(self.input(ForwardField::Label).clone()).into_any_element(),
                Vec::new(),
            ))
            .child(line("Start with RedShell", auto_start.into_any_element(), Vec::new()))
            .child(
                div().flex().justify_end().gap(space::S1_5).child(
                    Button::new("forward-done")
                        .label("Done")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, window, cx| _ = this.close(window, cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for ForwardList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.open.as_ref().map(|open| open.index);
        let rows: Vec<AnyElement> =
            self.forwards
                .clone()
                .iter()
                .enumerate()
                .map(|(index, form)| {
                    if open == Some(index) {
                        self.render_open(index, form, cx)
                    } else {
                        self.render_row(index, form, cx)
                    }
                })
                .collect();
        let empty = self.forwards.is_empty().then(|| {
            let t = cx.theme();
            div()
                .py(space::S2)
                .text_size(t.text_sm())
                .text_color(t.ui().muted_foreground)
                .child("Reach ports through this host, or open a SOCKS proxy.")
        });
        div().flex().flex_col().children(rows).children(empty).child(
            div().flex().pt(space::S2).child(
                Button::new("forward-add")
                    .label("Add Forward")
                    .icon(IconName::Plus)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            ),
        )
    }
}

/// A labelled control of the open forward, with its errors underneath.
fn field_line(label: &'static str, control: AnyElement, errors: Vec<String>, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .flex()
        .items_start()
        .gap(space::S3)
        .child(div().w(px(128.)).flex_none().pt(space::S1_5).text_size(t.text_sm()).child(label))
        .child(
            div().flex().flex_col().items_start().flex_1().min_w_0().gap(space::S1).child(control).children(
                errors.into_iter().map(|e| div().text_size(t.text_xs()).text_color(t.ui().destructive).child(e)),
            ),
        )
        .into_any_element()
}

/// The short tag in front of a closed forward.
fn kind_tag(kind: ForwardKind, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .flex_none()
        .w(px(56.))
        .text_size(t.text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(t.ui().muted_foreground)
        .child(kind.label().to_uppercase())
        .into_any_element()
}

fn kind_value(kind: ForwardKind) -> &'static str {
    match kind {
        ForwardKind::Local => "local",
        ForwardKind::Remote => "remote",
        ForwardKind::Dynamic => "dynamic",
    }
}

/// What a forward of `kind` does, in a line.
fn explanation(kind: ForwardKind) -> SharedString {
    match kind {
        ForwardKind::Local => "A port on this computer reaches a host the server can see.",
        ForwardKind::Remote => "A port on the server reaches a host this computer can see.",
        ForwardKind::Dynamic => "A SOCKS proxy on this computer that connects out from the server.",
    }
    .into()
}

fn placeholder(field: ForwardField) -> &'static str {
    match field {
        ForwardField::BindAddress | ForwardField::TargetHost => "localhost",
        ForwardField::BindPort => "8080",
        ForwardField::TargetPort => "80",
        ForwardField::Label => "Optional",
    }
}
