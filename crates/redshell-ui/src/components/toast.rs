//! Notifications (sonner-style stack, bottom right): transient ones, and
//! sticky ones that stay until their owner dismisses them.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Animation, AnimationExt, App, FontWeight, SharedString, Window, div, ease_out_quint, px};

use crate::components::button::{Button, ButtonSize, ButtonVariant};
use crate::components::icon::{Icon, IconName, IconSize};
use crate::theme::ThemeExt;

type ActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// A button on a toast (e.g. "Copy"). Clicking it also dismisses the toast.
#[derive(Clone)]
pub struct ToastAction {
    pub label: SharedString,
    pub run: ActionFn,
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToastAction").field("label", &self.label).finish()
    }
}

impl ToastAction {
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label: label.into(), run: Rc::new(run) }
    }

    /// Copies `text` to the clipboard.
    pub fn copy(text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new("Copy", move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: SharedString,
    pub body: Option<SharedString>,
    pub actions: Vec<ToastAction>,
    pub created: Instant,
    /// Stays until [`Toasts::dismiss`]ed.
    pub sticky: bool,
}

impl Toast {
    /// Toasts with actions stay longer, so there is time to use them.
    pub fn lifetime(&self) -> Duration {
        if self.actions.is_empty() { Toasts::LIFETIME } else { Toasts::LIFETIME * 2 }
    }

    fn expired(&self) -> bool {
        !self.sticky && self.created.elapsed() >= self.lifetime()
    }
}

/// Holds live toasts; owners call [`Toasts::prune`] on a timer.
#[derive(Debug, Default)]
pub struct Toasts {
    next: u64,
    /// Shared with the action buttons, which remove their toast when clicked.
    items: Rc<RefCell<Vec<Toast>>>,
}

impl Toasts {
    pub const LIFETIME: Duration = Duration::from_millis(4200);
    /// Most toasts shown at once.
    const MAX: usize = 4;

    pub fn push(&mut self, kind: ToastKind, title: impl Into<SharedString>, body: Option<String>) {
        self.push_with_action(kind, title, body, []);
    }

    /// Pushes a toast with buttons (`Some(action)` for a single one).
    pub fn push_with_action(
        &mut self,
        kind: ToastKind,
        title: impl Into<SharedString>,
        body: Option<String>,
        actions: impl IntoIterator<Item = ToastAction>,
    ) {
        self.add(kind, title.into(), body, actions.into_iter().collect(), false);
    }

    /// Pushes a toast that stays until [`Self::dismiss`] is called with the
    /// id returned.
    pub fn push_sticky(&mut self, kind: ToastKind, title: impl Into<SharedString>, body: Option<String>) -> u64 {
        self.add(kind, title.into(), body, Vec::new(), true)
    }

    /// Removes toast `id`; returns whether it was shown.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let mut items = self.items.borrow_mut();
        let before = items.len();
        items.retain(|t| t.id != id);
        before != items.len()
    }

    /// Adds a toast; past [`Self::MAX`] the oldest transient one goes.
    fn add(
        &mut self,
        kind: ToastKind,
        title: SharedString,
        body: Option<String>,
        actions: Vec<ToastAction>,
        sticky: bool,
    ) -> u64 {
        self.next += 1;
        let mut items = self.items.borrow_mut();
        items.push(Toast {
            id: self.next,
            kind,
            title,
            body: body.map(Into::into),
            actions,
            created: Instant::now(),
            sticky,
        });
        if items.len() > Self::MAX
            && let Some(oldest) = items.iter().position(|t| !t.sticky)
        {
            items.remove(oldest);
        }
        self.next
    }

    /// Drops expired toasts; returns whether anything changed.
    pub fn prune(&mut self) -> bool {
        let mut items = self.items.borrow_mut();
        let before = items.len();
        items.retain(|t| !t.expired());
        before != items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.borrow().is_empty()
    }

    pub fn render(&self, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let ui = *t.ui();
        let items = self.items.borrow();
        div().absolute().bottom(px(40.)).right(px(16.)).flex().flex_col().gap(px(8.)).w(px(340.)).children(
            items.iter().map(|toast| {
                let (accent, icon) = match toast.kind {
                    ToastKind::Info => (ui.foreground, IconName::Info),
                    ToastKind::Success => (ui.chart_2, IconName::Check),
                    ToastKind::Error => (ui.destructive, IconName::CircleAlert),
                };
                div()
                    .id(("toast", toast.id as usize))
                    .flex()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(t.radius_lg())
                    .border_1()
                    .border_color(ui.border)
                    .bg(ui.popover)
                    .shadow_lg()
                    .text_color(ui.popover_foreground)
                    .text_size(t.text_sm())
                    .child(div().flex_none().pt(px(1.)).child(Icon::new(icon).size(IconSize::Medium).color(accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(toast.title.clone()))
                            .children(toast.body.clone().map(|b| div().text_color(ui.muted_foreground).child(b)))
                            .when(!toast.actions.is_empty(), |d| d.child(self.render_actions(toast))),
                    )
                    .with_animation(
                        ("toast-in", toast.id as usize),
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                        |el, d| el.opacity(d).ml(px(24.0 * (1.0 - d))),
                    )
            }),
        )
    }

    /// The toast's buttons, in a row under its text. Their ids only need to
    /// be unique within the toast, whose own id scopes them.
    fn render_actions(&self, toast: &Toast) -> impl IntoElement + use<> {
        let id = toast.id;
        div().flex().flex_wrap().gap(px(6.)).pt(px(6.)).children(toast.actions.iter().enumerate().map(|(i, action)| {
            let run = action.run.clone();
            let items = self.items.clone();
            Button::new(("toast-action", i))
                .label(action.label.clone())
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Outline)
                .on_click(move |_, window, cx| {
                    run(window, cx);
                    items.borrow_mut().retain(|t| t.id != id);
                    window.refresh();
                })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_toasts_stay_until_dismissed() {
        let mut toasts = Toasts::default();
        let sticky = toasts.push_sticky(ToastKind::Info, "Touch your key", None);
        for n in 0..Toasts::MAX {
            toasts.push(ToastKind::Info, format!("transient {n}"), None);
        }
        let ids = |toasts: &Toasts| toasts.items.borrow().iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&toasts).len(), Toasts::MAX);
        assert!(ids(&toasts).contains(&sticky), "the oldest transient toast made room");
        toasts.items.borrow_mut().iter_mut().for_each(|t| t.created -= Toasts::LIFETIME * 3);
        assert!(toasts.prune());
        assert_eq!(ids(&toasts), [sticky]);
        assert!(toasts.dismiss(sticky));
        assert!(toasts.is_empty());
    }
}
