//! What closing tabs, panes or windows would end, whether that is worth a
//! question, and how the question says it. Every close confirmation words
//! the same facts the same way.

use gpui::{App, Entity};
use redshell_core::LaunchKind;
use redshell_core::settings::ConfirmPolicy;

use crate::terminal_view::TerminalView;

/// What closing some panes would end: the input of the confirmation policies.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Work {
    /// Tabs with at least one live pane.
    pub tabs: usize,
    /// Live panes whose session ends with them.
    pub sessions: usize,
    /// Live multiplexer and server panes: closing only detaches from their
    /// session.
    pub detached: usize,
    /// Panes in which a program other than an idle shell runs.
    pub programs: usize,
}

/// What stays after closing, for the end of a confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// History is off: nothing to point to.
    Nothing,
    /// The output can be found and restored from the history.
    History,
    /// The tabs reopen on the next start.
    Tabs,
}

impl Work {
    /// What closing one tab (or pane) made of `views` would end.
    pub fn of(views: &[Entity<TerminalView>], cx: &App) -> Self {
        let live: Vec<_> = views.iter().map(|v| v.read(cx)).filter(|v| v.is_alive()).collect();
        let detached = live.iter().filter(|v| matches!(v.kind(), LaunchKind::Multiplexer | LaunchKind::Remote)).count();
        Self {
            tabs: usize::from(!live.is_empty()),
            sessions: live.len() - detached,
            detached,
            programs: live.iter().filter(|v| v.has_running_job()).count(),
        }
    }

    /// Whether closing asks first under `policy`. Nothing that has already
    /// exited is worth a question, whatever the policy.
    pub fn asks(self, policy: ConfirmPolicy) -> bool {
        self.sessions + self.detached > 0 && policy.asks(self.programs > 0, self.tabs)
    }

    /// The body of a confirmation: what stops, what keeps running, and
    /// what is `kept` afterwards.
    pub fn summary(self, kept: Kept) -> String {
        let mut parts = Vec::new();
        match self.programs {
            0 => {}
            1 => parts.push("A program is running and will be stopped.".to_owned()),
            n => parts.push(format!("{n} programs are running and will be stopped.")),
        }
        match self.sessions {
            // A running program already says its session ends.
            1 if self.programs > 0 => {}
            0 => {}
            1 => parts.push("The session will end.".to_owned()),
            n => parts.push(format!("{n} sessions will end.")),
        }
        match self.detached {
            0 => {}
            1 => parts.push("A tmux, screen or server session only detaches and keeps running.".to_owned()),
            n => parts.push(format!("{n} tmux, screen or server sessions only detach and keep running.")),
        }
        parts.extend(kept.sentence().map(str::to_owned));
        parts.join(" ")
    }
}

impl Kept {
    /// What is kept, as the last sentence of a confirmation.
    pub fn sentence(self) -> Option<&'static str> {
        match self {
            Self::Nothing => None,
            Self::History => Some("The output stays in your history."),
            Self::Tabs => Some("Your tabs come back next time, with their output."),
        }
    }
}

impl std::ops::Add for Work {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            tabs: self.tabs + other.tabs,
            sessions: self.sessions + other.sessions,
            detached: self.detached + other.detached,
            programs: self.programs + other.programs,
        }
    }
}

impl std::iter::Sum for Work {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), std::ops::Add::add)
    }
}

/// How the kill confirmations describe what killing a multiplexer session
/// or window does.
pub const KILL_STOPS_PROGRAMS: &str = "Every program in it will be stopped. This cannot be undone.";

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Work = Work { tabs: 1, sessions: 1, detached: 0, programs: 0 };
    const BUSY: Work = Work { tabs: 1, sessions: 2, detached: 0, programs: 1 };
    const TMUX: Work = Work { tabs: 1, sessions: 0, detached: 1, programs: 0 };

    #[test]
    fn closing_only_exited_tabs_never_asks() {
        let exited = Work::default();
        assert!(!exited.asks(ConfirmPolicy::Always));
        assert!(IDLE.asks(ConfirmPolicy::Always));
        assert!(TMUX.asks(ConfirmPolicy::Always));
        assert!(!IDLE.asks(ConfirmPolicy::MultipleTabs));
        assert!([IDLE, IDLE, exited].into_iter().sum::<Work>().asks(ConfirmPolicy::MultipleTabs));
        assert_eq!([IDLE, BUSY].into_iter().sum::<Work>(), Work { tabs: 2, sessions: 3, detached: 0, programs: 1 });
    }

    #[test]
    fn summaries_say_what_ends_and_what_stays() {
        assert_eq!(IDLE.summary(Kept::Nothing), "The session will end.");
        assert_eq!(
            Work { programs: 1, ..IDLE }.summary(Kept::History),
            "A program is running and will be stopped. The output stays in your history."
        );
        assert_eq!(
            (BUSY + TMUX).summary(Kept::Tabs),
            "A program is running and will be stopped. 2 sessions will end. A tmux, screen or server session \
             only detaches and keeps running. Your tabs come back next time, with their output."
        );
        assert_eq!(
            (TMUX + TMUX).summary(Kept::Nothing),
            "2 tmux, screen or server sessions only detach and keep running."
        );
    }
}
