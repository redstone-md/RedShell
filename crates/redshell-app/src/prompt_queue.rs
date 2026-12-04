//! Which window shows each askpass question, and in what order a window
//! shows them. Pure bookkeeping, so it is tested without a window.
//!
//! A question from a pane goes to the window holding that pane; one no pane
//! owns goes to the active window. Each window shows one dialog at a time
//! and keeps the rest waiting in order; notices ("touch your security key")
//! are shown beside the dialogs and kept until ssh withdraws them.

use std::collections::VecDeque;

use redshell_core::SessionId;

use crate::askpass::RequestId;

/// One open window, as routing sees it.
#[derive(Debug, Clone)]
pub struct WindowPanes<W> {
    pub window: W,
    /// The window has the keyboard (the platform's active window).
    pub active: bool,
    /// The sessions of its panes.
    pub panes: Vec<SessionId>,
}

/// The window that shows a question asked from `pane`: the one holding the
/// pane; for a question no pane owns, the active window, else the first.
/// `None` when nobody can answer: the pane is gone, or no window is open.
pub fn route<W: Copy>(pane: Option<SessionId>, windows: &[WindowPanes<W>]) -> Option<W> {
    let found = match pane {
        Some(pane) => windows.iter().find(|w| w.panes.contains(&pane)),
        None => windows.iter().find(|w| w.active).or(windows.first()),
    };
    found.map(|w| w.window)
}

/// Where a question was in its window's queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The dialog on screen.
    Shown,
    /// A dialog waiting its turn.
    Waiting,
    Notice,
}

#[derive(Debug)]
struct Queued<R> {
    id: RequestId,
    pane: Option<SessionId>,
    item: R,
}

/// The questions of one window: dialogs in arrival order (the first is on
/// screen) and notices. Dropping an item is up to `R` (an
/// [`AskpassRequest`](crate::askpass::AskpassRequest) cancels).
#[derive(Debug)]
pub struct PromptQueue<R> {
    dialogs: VecDeque<Queued<R>>,
    notices: Vec<Queued<R>>,
}

impl<R> Default for PromptQueue<R> {
    fn default() -> Self {
        Self { dialogs: VecDeque::new(), notices: Vec::new() }
    }
}

impl<R> PromptQueue<R> {
    /// Queues a dialog; `true` when it is shown right away.
    pub fn push_dialog(&mut self, id: RequestId, pane: Option<SessionId>, item: R) -> bool {
        self.dialogs.push_back(Queued { id, pane, item });
        self.dialogs.len() == 1
    }

    pub fn push_notice(&mut self, id: RequestId, pane: Option<SessionId>, item: R) {
        self.notices.push(Queued { id, pane, item });
    }

    /// The dialog on screen.
    pub fn shown(&self) -> Option<&R> {
        self.dialogs.front().map(|q| &q.item)
    }

    /// Takes the dialog on screen once it is answered; the next one waiting
    /// is shown in its place.
    pub fn take_shown(&mut self) -> Option<R> {
        self.dialogs.pop_front().map(|q| q.item)
    }

    /// Takes request `id` out, wherever it is (ssh withdrew it).
    pub fn withdraw(&mut self, id: RequestId) -> Option<(Slot, R)> {
        if let Some(at) = self.dialogs.iter().position(|q| q.id == id) {
            let slot = if at == 0 { Slot::Shown } else { Slot::Waiting };
            return self.dialogs.remove(at).map(|q| (slot, q.item));
        }
        let at = self.notices.iter().position(|q| q.id == id)?;
        Some((Slot::Notice, self.notices.remove(at).item))
    }

    /// Takes out everything `pane` asked (its tab closed), in queue order.
    pub fn forget_pane(&mut self, pane: SessionId) -> Vec<(Slot, R)> {
        let mut gone = Vec::new();
        let dialogs = std::mem::take(&mut self.dialogs);
        for (at, queued) in dialogs.into_iter().enumerate() {
            if queued.pane == Some(pane) {
                gone.push((if at == 0 { Slot::Shown } else { Slot::Waiting }, queued.item));
            } else {
                self.dialogs.push_back(queued);
            }
        }
        let (mine, others) = std::mem::take(&mut self.notices).into_iter().partition(|q| q.pane == Some(pane));
        self.notices = others;
        gone.extend(mine.into_iter().map(|q: Queued<R>| (Slot::Notice, q.item)));
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(window: u8, active: bool, panes: &[SessionId]) -> WindowPanes<u8> {
        WindowPanes { window, active, panes: panes.to_vec() }
    }

    #[test]
    fn questions_go_to_the_window_of_their_pane() {
        let (a, b, gone) =
            (redshell_core::new_session_id(), redshell_core::new_session_id(), redshell_core::new_session_id());
        let windows = [window(1, true, &[a]), window(2, false, &[b])];
        assert_eq!(route(Some(b), &windows), Some(2), "not the active window");
        assert_eq!(route(Some(gone), &windows), None, "a closed pane's question is cancelled");
        assert_eq!(route(None, &windows), Some(1), "no pane: the active window");
        assert_eq!(route(None, &[window(1, false, &[]), window(2, false, &[])]), Some(1), "none active: the first");
        assert_eq!(route(None, &[] as &[WindowPanes<u8>]), None);
    }

    #[test]
    fn dialogs_wait_their_turn_and_notices_do_not() {
        let mut queue = PromptQueue::default();
        assert!(queue.push_dialog(1, None, "first"));
        assert!(!queue.push_dialog(2, None, "second"));
        queue.push_notice(3, None, "touch");
        assert_eq!(queue.shown(), Some(&"first"));
        assert_eq!(queue.take_shown(), Some("first"));
        assert_eq!(queue.shown(), Some(&"second"));
        assert_eq!(queue.withdraw(3), Some((Slot::Notice, "touch")));
        assert_eq!(queue.withdraw(3), None);
    }

    #[test]
    fn a_waiting_question_can_be_withdrawn_without_touching_the_shown_one() {
        let mut queue = PromptQueue::default();
        queue.push_dialog(1, None, "shown");
        queue.push_dialog(2, None, "waiting");
        queue.push_dialog(3, None, "last");
        assert_eq!(queue.withdraw(2), Some((Slot::Waiting, "waiting")));
        assert_eq!(queue.shown(), Some(&"shown"));
        assert_eq!(queue.withdraw(1), Some((Slot::Shown, "shown")));
        assert_eq!(queue.shown(), Some(&"last"));
    }

    #[test]
    fn closing_a_tab_takes_its_questions_out() {
        let (closed, open) = (redshell_core::new_session_id(), redshell_core::new_session_id());
        let mut queue = PromptQueue::default();
        queue.push_dialog(1, Some(closed), "closed shown");
        queue.push_dialog(2, Some(open), "open");
        queue.push_dialog(3, Some(closed), "closed waiting");
        queue.push_notice(4, Some(closed), "closed notice");
        queue.push_notice(5, None, "other notice");
        let gone = queue.forget_pane(closed);
        assert_eq!(
            gone,
            [(Slot::Shown, "closed shown"), (Slot::Waiting, "closed waiting"), (Slot::Notice, "closed notice")]
        );
        assert_eq!(queue.shown(), Some(&"open"));
        assert_eq!(queue.withdraw(5), Some((Slot::Notice, "other notice")));
    }
}
