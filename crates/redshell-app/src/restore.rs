//! How each tab saved at exit comes back on the next start.
//!
//! A tab comes back with its name and its split layout, minus the panes
//! that cannot come back (their neighbours take their space). Sessions no
//! saved layout holds, which is every tab of a RedShell that saved no
//! layouts, come back as a tab each.
//!
//! Panes attached to a tmux or screen session re-attach to that session
//! instead of starting over. A session the user picked is never created
//! again: if it is gone, the pane shows the multiplexer's error. Sessions
//! RedShell named itself (`multiplexer.auto_attach_local`) are plain shells
//! to the user, so after a reboot they simply start fresh, in the last
//! directory RedShell knew for the pane (tmux does not report the directory
//! of the shell inside it, so usually the one the pane was opened in).
//!
//! Panes of a RedShell server's session attach to it again; when it is gone,
//! the pane closes and says so.

use std::collections::{HashMap, HashSet};

use redshell_app::remote::SessionRef;
use redshell_core::{LaunchKind, SessionId};
use redshell_history::{SavedTab, SessionRecord};
use redshell_remote::{MuxRef, NativeRef};
use serde::{Deserialize, Serialize};

use crate::editor::is_shell;
use crate::panes::PaneNode;

/// What is saved of a tab's panes: their sessions in the split layout, and
/// the one that was active.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabLayout {
    pub root: PaneNode<SessionId>,
    pub active: SessionId,
}

impl TabLayout {
    /// A tab of one pane.
    pub fn single(session: SessionId) -> Self {
        Self { root: PaneNode::Leaf(session), active: session }
    }
}

/// How one saved pane is reopened.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneStep {
    /// Runs the saved command again.
    Relaunch {
        record: Box<SessionRecord>,
        /// Start in the pane's last known directory.
        last_cwd: bool,
        /// Replay the recorded scrollback first (multiplexers redraw instead).
        replay: bool,
    },
    /// Re-attaches a session the user chose, without creating it.
    Reattach { record: Box<SessionRecord>, mux: MuxRef },
    /// Attaches a RedShell server's session again.
    Remote { record: Box<SessionRecord>, target: SessionRef },
}

/// How one saved tab, or one natively attached tmux session, is reopened.
#[derive(Debug, PartialEq)]
pub enum RestoreStep {
    /// Opens a tab of `panes`, focusing `active_pane` when it came back.
    /// `active` marks the tab that was active.
    Tab { panes: PaneNode<PaneStep>, active_pane: SessionId, name: Option<String>, active: bool },
    /// Re-attaches a tmux session natively, which brings back every window
    /// of it in tmux's layout. `sessions` are the saved records of its panes.
    Native { native: NativeRef, sessions: Vec<SessionId> },
}

/// What becomes of one saved session.
enum Reopen {
    Pane(PaneStep),
    Native(NativeRef),
}

/// How `record` comes back, if it does.
fn reopen(record: SessionRecord) -> Option<Reopen> {
    if let Some(native) = NativeRef::parse(&record.profile.id) {
        return Some(Reopen::Native(native));
    }
    if let Some(target) = SessionRef::parse(&record.profile.id) {
        return Some(Reopen::Pane(PaneStep::Remote { record: Box::new(record), target }));
    }
    // Panes without a command, and local programs opened on a file (the
    // config editor), are not started again.
    if record.profile.command.program.is_empty()
        || record.profile.kind == LaunchKind::Shell && !is_shell(&record.profile)
    {
        return None;
    }
    let kind = record.profile.kind;
    let mux = MuxRef::parse(&record.profile.id).filter(|_| kind == LaunchKind::Multiplexer);
    Some(Reopen::Pane(match mux {
        Some(mux) if !mux.is_generated() => PaneStep::Reattach { record: Box::new(record), mux },
        generated => PaneStep::Relaunch {
            last_cwd: is_shell(&record.profile) || generated.is_some(),
            replay: kind != LaunchKind::Multiplexer,
            record: Box::new(record),
        },
    }))
}

/// Turns the sessions open at exit (in tab order) and the saved tabs into
/// restore steps. A native tmux session is attached once, where its first
/// pane was. A saved layout that does not hold together is ignored, so its
/// sessions come back as a tab each.
pub fn plan(records: Vec<SessionRecord>, saved: Vec<SavedTab<TabLayout>>) -> Vec<RestoreStep> {
    let mut tabs: Vec<_> = saved.into_iter().filter(|t| t.layout.root.is_sound()).collect();
    let laid_out: HashSet<SessionId> = tabs.iter().flat_map(|t| t.layout.root.leaves()).collect();
    let single = |id| SavedTab { layout: TabLayout::single(id), name: None, active: false };
    tabs.extend(records.iter().map(|r| r.id).filter(|id| !laid_out.contains(id)).map(single));
    let mut open: HashMap<SessionId, SessionRecord> = records.into_iter().map(|r| (r.id, r)).collect();

    let mut steps = Vec::new();
    for tab in tabs {
        let panes = tab.layout.root.filter_map(|id| match reopen(open.remove(&id)?)? {
            Reopen::Pane(step) => Some(step),
            Reopen::Native(native) => {
                add_native(&mut steps, native, id);
                None
            }
        });
        if let Some(panes) = panes {
            steps.push(RestoreStep::Tab { panes, active_pane: tab.layout.active, name: tab.name, active: tab.active });
        }
    }
    steps
}

/// Adds `session` to the step attaching `native`, or adds that step.
fn add_native(steps: &mut Vec<RestoreStep>, native: NativeRef, session: SessionId) {
    let pending = steps.iter_mut().find_map(|step| match step {
        RestoreStep::Native { native: n, sessions } if *n == native => Some(sessions),
        _ => None,
    });
    match pending {
        Some(sessions) => sessions.push(session),
        None => steps.push(RestoreStep::Native { native, sessions: vec![session] }),
    }
}

#[cfg(test)]
mod tests {
    use redshell_core::{CommandSpec, LaunchProfile, new_session_id};

    use super::*;
    use crate::panes::Axis;

    fn record(id: &str, kind: LaunchKind, program: &str) -> SessionRecord {
        SessionRecord {
            id: new_session_id(),
            profile: LaunchProfile {
                id: id.into(),
                name: id.into(),
                kind,
                description: String::new(),
                available: true,
                command: if program.is_empty() { CommandSpec::default() } else { CommandSpec::new(program) },
            },
            title: id.into(),
            cwd: None,
            started_at: 0,
            ended_at: None,
            exit_code: None,
            bytes: 0,
            cols: 80,
            rows: 24,
            open_tab: true,
            pinned: false,
        }
    }

    fn shell() -> SessionRecord {
        record("shell:bash", LaunchKind::Shell, "bash")
    }

    fn pane(step: &PaneStep) -> String {
        match step {
            PaneStep::Relaunch { record, last_cwd, replay } => {
                let what = match (last_cwd, replay) {
                    (true, true) => "relaunch+cwd+replay",
                    (true, false) => "relaunch+cwd",
                    (false, true) => "relaunch+replay",
                    (false, false) => "relaunch",
                };
                format!("{what} {}", record.profile.id)
            }
            PaneStep::Reattach { record, .. } => format!("reattach {}", record.profile.id),
            PaneStep::Remote { target, .. } => format!("attach {} on {}", target.session, target.server),
        }
    }

    /// One line per step, panes of a tab separated by `|`, for compact assertions.
    fn summary(steps: &[RestoreStep]) -> Vec<String> {
        steps
            .iter()
            .map(|s| match s {
                RestoreStep::Tab { panes, .. } => panes.leaves().iter().map(pane).collect::<Vec<_>>().join(" | "),
                RestoreStep::Native { native, sessions } => format!("native {native} x{}", sessions.len()),
            })
            .collect()
    }

    /// The saved tab H[a, V[b, c]] with `b` active.
    fn split_tab(a: &SessionRecord, b: &SessionRecord, c: &SessionRecord) -> SavedTab<TabLayout> {
        let mut root = PaneNode::Leaf(a.id);
        root.split(&a.id, b.id, Axis::Horizontal);
        root.split(&b.id, c.id, Axis::Vertical);
        SavedTab { layout: TabLayout { root, active: b.id }, name: Some("build".into()), active: true }
    }

    #[test]
    fn every_kind_of_tab() {
        let records = vec![
            shell(),
            record("mux:local:tmux:work", LaunchKind::Multiplexer, "tmux"),
            record("mux:local:tmux:redshell-1a2b3c", LaunchKind::Multiplexer, "tmux"),
            record("ssh:box", LaunchKind::Ssh, "ssh"),
            record("agent:claude", LaunchKind::Agent, "claude"),
            record("remote:https://pi.example#k3x", LaunchKind::Remote, ""),
        ];
        assert_eq!(
            summary(&plan(records, Vec::new())),
            [
                "relaunch+cwd+replay shell:bash",
                "reattach mux:local:tmux:work",
                "relaunch+cwd mux:local:tmux:redshell-1a2b3c",
                "relaunch+replay ssh:box",
                "relaunch+replay agent:claude",
                "attach k3x on https://pi.example",
            ]
        );
    }

    #[test]
    fn native_sessions_attach_once_in_place() {
        let records = vec![
            record("tmux-native:local:work", LaunchKind::Multiplexer, ""),
            shell(),
            record("tmux-native:local:work", LaunchKind::Multiplexer, ""),
            record("tmux-native:ssh:box:work", LaunchKind::Multiplexer, ""),
        ];
        let steps = plan(records.clone(), Vec::new());
        assert_eq!(
            summary(&steps),
            [
                "native tmux-native:local:work x2",
                "relaunch+cwd+replay shell:bash",
                "native tmux-native:ssh:box:work x1"
            ]
        );
        let RestoreStep::Native { sessions, .. } = &steps[0] else { unreachable!() };
        assert_eq!(*sessions, [records[0].id, records[2].id]);
    }

    #[test]
    fn tabs_without_a_command_are_skipped() {
        assert!(plan(vec![record("plugin:viewer", LaunchKind::Plugin, "")], Vec::new()).is_empty());
    }

    #[test]
    fn the_config_editor_is_not_reopened() {
        assert!(plan(vec![record("editor:config", LaunchKind::Shell, "nvim")], Vec::new()).is_empty());
    }

    #[test]
    fn mux_ids_only_count_for_multiplexer_tabs() {
        let steps = plan(vec![record("mux:local:tmux:work", LaunchKind::Plugin, "x")], Vec::new());
        assert_eq!(summary(&steps), ["relaunch+replay mux:local:tmux:work"]);
    }

    #[test]
    fn saved_tabs_come_back_with_layout_name_and_focus() {
        let (a, b, c, d) = (shell(), shell(), shell(), shell());
        let other = SavedTab { layout: TabLayout::single(d.id), name: None, active: false };
        let saved = vec![split_tab(&a, &b, &c), other];
        let steps = plan(vec![a.clone(), b.clone(), c.clone(), d.clone()], saved.clone());
        assert_eq!(steps.len(), 2);
        let RestoreStep::Tab { panes, active_pane, name, active } = &steps[0] else { unreachable!() };
        let ids = panes.clone().map(|step| match step {
            PaneStep::Relaunch { record, .. } | PaneStep::Reattach { record, .. } | PaneStep::Remote { record, .. } => {
                record.id
            }
        });
        assert_eq!(ids, saved[0].layout.root);
        assert_eq!((*active_pane, name.as_deref(), *active), (b.id, Some("build"), true));
        assert!(matches!(&steps[1], RestoreStep::Tab { name: None, active: false, .. }));
    }

    #[test]
    fn panes_that_cannot_come_back_leave_the_layout() {
        // b is the config editor and c is no longer in the history.
        let (a, b, c) = (shell(), record("editor:config", LaunchKind::Shell, "nvim"), shell());
        let steps = plan(vec![a.clone(), b.clone()], vec![split_tab(&a, &b, &c)]);
        let [RestoreStep::Tab { panes, .. }] = steps.as_slice() else { panic!("{steps:?}") };
        assert!(matches!(panes, PaneNode::Leaf(PaneStep::Relaunch { record, .. }) if record.id == a.id));
    }

    #[test]
    fn sessions_no_layout_holds_follow_as_a_tab_each() {
        let (a, b, c, d) = (shell(), shell(), shell(), record("ssh:box", LaunchKind::Ssh, "ssh"));
        let steps = plan(vec![d, a.clone(), b.clone(), c.clone()], vec![split_tab(&a, &b, &c)]);
        assert_eq!(
            summary(&steps),
            [
                "relaunch+cwd+replay shell:bash | relaunch+cwd+replay shell:bash | relaunch+cwd+replay shell:bash",
                "relaunch+replay ssh:box",
            ]
        );
    }

    #[test]
    fn a_layout_that_does_not_hold_together_is_ignored() {
        let (a, b) = (shell(), shell());
        let root = PaneNode::Split {
            axis: Axis::Horizontal,
            children: vec![PaneNode::Leaf(a.id), PaneNode::Leaf(b.id)],
            ratios: vec![1.0],
        };
        let saved = vec![SavedTab { layout: TabLayout { root, active: a.id }, name: Some("x".into()), active: true }];
        let steps = plan(vec![a, b], saved);
        assert_eq!(summary(&steps), ["relaunch+cwd+replay shell:bash", "relaunch+cwd+replay shell:bash"]);
    }

    #[test]
    fn native_tabs_are_left_to_tmux() {
        let (a, b) = (record("tmux-native:local:work", LaunchKind::Multiplexer, ""), shell());
        let (c, d) = (record("tmux-native:local:work", LaunchKind::Multiplexer, ""), shell());
        let mut root = PaneNode::Leaf(a.id);
        root.split(&a.id, c.id, Axis::Vertical);
        let native = SavedTab { layout: TabLayout { root, active: a.id }, name: None, active: false };
        let saved = vec![SavedTab { layout: TabLayout::single(b.id), name: None, active: true }, native];
        let steps = plan(vec![a, b, c, d], saved);
        assert_eq!(
            summary(&steps),
            ["relaunch+cwd+replay shell:bash", "native tmux-native:local:work x2", "relaunch+cwd+replay shell:bash"]
        );
    }
}
