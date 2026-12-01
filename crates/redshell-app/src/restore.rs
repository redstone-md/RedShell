//! How each tab saved at exit comes back on the next start.
//!
//! Tabs attached to a tmux or screen session re-attach to that session
//! instead of starting over. A session the user picked is never created
//! again: if it is gone, the tab shows the multiplexer's error. Sessions
//! RedShell named itself (`multiplexer.auto_attach_local`) are plain shells
//! to the user, so after a reboot they simply start fresh, in the last
//! directory RedShell knew for the tab (tmux does not report the directory
//! of the shell inside it, so usually the one the tab was opened in).

use redshell_core::{LaunchKind, SessionId};
use redshell_history::SessionRecord;
use redshell_remote::{MuxRef, NativeRef};

use crate::editor::is_shell;

/// How one saved tab, or one natively attached tmux session, is reopened.
#[derive(Debug, PartialEq)]
pub enum RestoreStep {
    /// Runs the saved command again.
    Relaunch {
        record: SessionRecord,
        /// Start in the tab's last known directory.
        last_cwd: bool,
        /// Replay the recorded scrollback first (multiplexers redraw instead).
        replay: bool,
    },
    /// Re-attaches a session the user chose, without creating it.
    Reattach { record: SessionRecord, mux: MuxRef },
    /// Re-attaches a tmux session natively, which brings back every window
    /// of it. `sessions` are the saved records of its panes.
    Native { native: NativeRef, sessions: Vec<SessionId> },
}

/// Turns the saved tabs (in tab order) into restore steps. A native tmux
/// session is attached once, where its first tab was.
pub fn plan(records: Vec<SessionRecord>) -> Vec<RestoreStep> {
    let mut steps = Vec::new();
    for record in records {
        if let Some(native) = NativeRef::parse(&record.profile.id) {
            let pending = steps.iter_mut().find_map(|step| match step {
                RestoreStep::Native { native: n, sessions } if *n == native => Some(sessions),
                _ => None,
            });
            match pending {
                Some(sessions) => sessions.push(record.id),
                None => steps.push(RestoreStep::Native { native, sessions: vec![record.id] }),
            }
            continue;
        }
        // Tabs without a command, and local programs opened on a file (the
        // config editor), are not started again.
        if record.profile.command.program.is_empty()
            || record.profile.kind == LaunchKind::Shell && !is_shell(&record.profile)
        {
            continue;
        }
        let kind = record.profile.kind;
        let mux = MuxRef::parse(&record.profile.id).filter(|_| kind == LaunchKind::Multiplexer);
        steps.push(match mux {
            Some(mux) if !mux.is_generated() => RestoreStep::Reattach { record, mux },
            generated => RestoreStep::Relaunch {
                last_cwd: is_shell(&record.profile) || generated.is_some(),
                replay: kind != LaunchKind::Multiplexer,
                record,
            },
        });
    }
    steps
}

#[cfg(test)]
mod tests {
    use redshell_core::{CommandSpec, LaunchProfile, new_session_id};

    use super::*;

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

    /// The steps as (kind, profile id) pairs, for compact assertions.
    fn summary(steps: &[RestoreStep]) -> Vec<(&'static str, String)> {
        steps
            .iter()
            .map(|s| match s {
                RestoreStep::Relaunch { record, last_cwd, replay } => {
                    let what = match (last_cwd, replay) {
                        (true, true) => "relaunch+cwd+replay",
                        (true, false) => "relaunch+cwd",
                        (false, true) => "relaunch+replay",
                        (false, false) => "relaunch",
                    };
                    (what, record.profile.id.clone())
                }
                RestoreStep::Reattach { record, .. } => ("reattach", record.profile.id.clone()),
                RestoreStep::Native { native, sessions } => ("native", format!("{native} x{}", sessions.len())),
            })
            .collect()
    }

    #[test]
    fn every_kind_of_tab() {
        let records = vec![
            record("shell:bash", LaunchKind::Shell, "bash"),
            record("mux:local:tmux:work", LaunchKind::Multiplexer, "tmux"),
            record("mux:local:tmux:redshell-1a2b3c", LaunchKind::Multiplexer, "tmux"),
            record("ssh:box", LaunchKind::Ssh, "ssh"),
            record("agent:claude", LaunchKind::Agent, "claude"),
        ];
        assert_eq!(
            summary(&plan(records)),
            [
                ("relaunch+cwd+replay", "shell:bash".to_owned()),
                ("reattach", "mux:local:tmux:work".to_owned()),
                ("relaunch+cwd", "mux:local:tmux:redshell-1a2b3c".to_owned()),
                ("relaunch+replay", "ssh:box".to_owned()),
                ("relaunch+replay", "agent:claude".to_owned()),
            ]
        );
    }

    #[test]
    fn native_sessions_attach_once_in_place() {
        let records = vec![
            record("tmux-native:local:work", LaunchKind::Multiplexer, ""),
            record("shell:bash", LaunchKind::Shell, "bash"),
            record("tmux-native:local:work", LaunchKind::Multiplexer, ""),
            record("tmux-native:ssh:box:work", LaunchKind::Multiplexer, ""),
        ];
        let steps = plan(records.clone());
        assert_eq!(
            summary(&steps),
            [
                ("native", "tmux-native:local:work x2".to_owned()),
                ("relaunch+cwd+replay", "shell:bash".to_owned()),
                ("native", "tmux-native:ssh:box:work x1".to_owned()),
            ]
        );
        let RestoreStep::Native { sessions, .. } = &steps[0] else { unreachable!() };
        assert_eq!(*sessions, [records[0].id, records[2].id]);
    }

    #[test]
    fn tabs_without_a_command_are_skipped() {
        assert!(plan(vec![record("plugin:viewer", LaunchKind::Plugin, "")]).is_empty());
    }

    #[test]
    fn the_config_editor_is_not_reopened() {
        assert!(plan(vec![record("editor:config", LaunchKind::Shell, "nvim")]).is_empty());
    }

    #[test]
    fn mux_ids_only_count_for_multiplexer_tabs() {
        let steps = plan(vec![record("mux:local:tmux:work", LaunchKind::Plugin, "x")]);
        assert_eq!(summary(&steps), [("relaunch+replay", "mux:local:tmux:work".to_owned())]);
    }
}
