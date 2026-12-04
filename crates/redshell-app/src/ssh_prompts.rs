//! The questions ssh asks through RedShell (see [`redshell_app::askpass`]),
//! as the windows show them.
//!
//! Each question goes to the window holding the pane whose ssh asks, or to
//! the active window when no pane owns it ([`prompt_queue::route`]). A
//! window shows one dialog at a time; the others wait in order. The dialog
//! is drawn above any other overlay instead of replacing it, so an open
//! settings dialog or host editor is still there once it is answered, and
//! ssh never waits on a dialog the user has to close first. Notices ("touch
//! your security key") are sticky toasts. Closing a pane cancels what it
//! asked.
//!
//! This is a child module of `workspace` so it can manage the overlays
//! directly.

use futures::StreamExt as _;
use gpui::WindowHandle;
use redshell_app::askpass::{AskpassEvent, AskpassRequest, RequestId};
use redshell_app::prompt_queue::{Slot, WindowPanes, route};
use redshell_remote::Prompt;

use super::*;
use crate::prompt_dialog::{PromptDialog, PromptEvent};

impl Workspace {
    /// Shows ssh's questions in the windows they belong to, for as long as
    /// the app runs.
    pub fn answer_askpass_requests(cx: &mut App) {
        let Some(mut events) = cx.global::<AppState>().askpass.as_ref().and_then(|b| b.take_events()) else { return };
        cx.spawn(async move |cx| {
            while let Some(event) = events.next().await {
                if cx.update(|cx| Self::deliver(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Hands `event` to the window it belongs to. A question nobody can
    /// answer (its pane closed, no window open) is dropped, which cancels it.
    fn deliver(event: AskpassEvent, cx: &mut App) {
        let windows: Vec<WindowHandle<Workspace>> =
            cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
        match event {
            AskpassEvent::Request(request) => {
                let active = cx.active_window().map(|w| w.window_id());
                let panes: Vec<_> = windows
                    .iter()
                    .filter_map(|handle| {
                        let ws = handle.read(cx).ok()?;
                        let panes = ws.tabs.iter().flat_map(Tab::views).map(|v| v.read(cx).session).collect();
                        Some(WindowPanes { window: *handle, active: Some(handle.window_id()) == active, panes })
                    })
                    .collect();
                if let Some(handle) = route(request.pane, &panes) {
                    handle.update(cx, |ws, window, cx| ws.ask(request, window, cx)).ok();
                }
            }
            AskpassEvent::Closed(id) => {
                for handle in windows {
                    handle.update(cx, |ws, window, cx| ws.withdraw_prompt(id, window, cx)).ok();
                }
            }
        }
    }

    /// Shows `request` now, or once the questions before it are answered.
    fn ask(&mut self, request: AskpassRequest, window: &mut Window, cx: &mut Context<Self>) {
        let (id, pane) = (request.id, request.pane);
        if let Prompt::Notice { text } = &request.prompt {
            let toast =
                self.toasts.push_sticky(ToastKind::Info, text.clone(), Some(format!("Connecting to {}", request.host)));
            self.notice_toasts.insert(id, toast);
            self.prompts.push_notice(id, pane, request);
        } else if self.prompts.push_dialog(id, pane, request) {
            self.show_prompt(window, cx);
        }
        cx.notify();
    }

    /// ssh withdrew request `id` (it went away, or nobody answered in time).
    fn withdraw_prompt(&mut self, id: RequestId, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.prompts.withdraw(id).into_iter().collect();
        self.prompts_removed(gone, window, cx);
    }

    /// Cancels what the pane `session` asked: it is closing.
    pub(super) fn forget_prompts_of(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.prompts.forget_pane(session);
        self.prompts_removed(gone, window, cx);
    }

    /// Closes what showed the requests `gone` (dropping them cancels the
    /// ones still open) and shows the next dialog if the shown one went.
    fn prompts_removed(&mut self, gone: Vec<(Slot, AskpassRequest)>, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = false;
        for (slot, request) in gone {
            match slot {
                Slot::Shown => next = true,
                Slot::Waiting => {}
                Slot::Notice => {
                    if let Some(toast) = self.notice_toasts.remove(&request.id) {
                        self.toasts.dismiss(toast);
                    }
                }
            }
        }
        if next {
            self.show_prompt(window, cx);
        }
        cx.notify();
    }

    /// Shows the dialog of the first question waiting, or none; the
    /// keyboard then goes back to what is underneath.
    fn show_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompts.shown().map(|request| {
            let dialog = cx.new(|cx| PromptDialog::new(request, window, cx));
            let sub = cx.subscribe_in(&dialog, window, Self::on_prompt_event);
            (dialog, sub)
        });
        let closed = prompt.is_none();
        self.prompt = prompt;
        if closed {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn on_prompt_event(
        &mut self,
        _: &Entity<PromptDialog>,
        ev: &PromptEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self.prompts.take_shown() else { return };
        match ev.clone() {
            PromptEvent::Answer { secret, remember } => request.answer(secret, remember),
            PromptEvent::Yes => request.confirm(true),
            PromptEvent::Cancel => request.cancel(),
        }
        self.show_prompt(window, cx);
    }
}
