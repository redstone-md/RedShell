//! Where the program of a tab runs, read from its launch profile.

use redshell_core::settings::MultiplexerSettings;
use redshell_core::{LaunchKind, LaunchProfile};

use crate::mux::MuxTarget;
use crate::session_ref::{MuxRef, NativeRef};
use crate::ssh::SshProvider;

impl MuxTarget {
    /// The machine a tab opened from `profile` runs its program on: an SSH
    /// host (directly, through an auto-attached multiplexer, or tmux over
    /// SSH in either mode), WSL, or this machine. `None` when the profile
    /// names an SSH host that is no longer configured.
    pub fn of_profile(profile: &LaunchProfile, settings: &MultiplexerSettings, ssh: &SshProvider) -> Option<Self> {
        if let Some(native) = NativeRef::parse(&profile.id) {
            // Native `local` sessions run wherever local tmux does (WSL on some Windows setups).
            return match native.key.as_str() {
                "local" => Some(Self::local(settings)),
                key => Self::from_id_part(key, settings, ssh),
            };
        }
        if let Some(mux) = MuxRef::parse(&profile.id) {
            return Self::from_id_part(&mux.target, settings, ssh);
        }
        match profile.kind {
            LaunchKind::Ssh => Self::from_id_part(&profile.id, settings, ssh),
            // It runs on a RedShell server, which is none of these places.
            LaunchKind::Remote => None,
            LaunchKind::Shell if is_wsl(&profile.command.program) => {
                Some(Self::Wsl { distribution: wsl_distribution(&profile.command.args) })
            }
            _ => Some(Self::Local),
        }
    }
}

/// `wsl`, `wsl.exe` or a full path to either (Windows separators included).
fn is_wsl(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    name.eq_ignore_ascii_case("wsl") || name.eq_ignore_ascii_case("wsl.exe")
}

/// The distribution picked by `wsl.exe -d <name>` / `--distribution <name>`.
fn wsl_distribution(args: &[String]) -> Option<String> {
    args.windows(2).find(|w| w[0] == "-d" || w[0] == "--distribution").map(|w| w[1].clone())
}

#[cfg(test)]
mod tests {
    use redshell_core::CommandSpec;
    use redshell_core::settings::{MultiplexerKind, SshHost, SshSettings};

    use super::*;

    fn provider() -> SshProvider {
        let host = SshHost { name: "box".into(), host: "box.example.com".into(), ..Default::default() };
        SshProvider::new(&SshSettings { hosts: vec![host], import_ssh_config: false, ..Default::default() })
    }

    fn profile(id: &str, kind: LaunchKind, command: CommandSpec) -> LaunchProfile {
        LaunchProfile { id: id.into(), kind, command, ..Default::default() }
    }

    fn label(p: &LaunchProfile) -> Option<String> {
        MuxTarget::of_profile(p, &MultiplexerSettings::default(), &provider()).map(|t| t.label())
    }

    #[test]
    fn remote_profiles_resolve_to_their_host() {
        let ssh = profile("ssh:box", LaunchKind::Ssh, CommandSpec::new("ssh"));
        let mux = MuxRef { target: "ssh:box".into(), kind: MultiplexerKind::Tmux, session: "main".into() };
        let native = NativeRef { key: "ssh:box".into(), session: "main".into() };
        for p in [
            ssh,
            profile(&mux.to_string(), LaunchKind::Multiplexer, CommandSpec::new("ssh")),
            profile(&native.to_string(), LaunchKind::Multiplexer, CommandSpec::default()),
        ] {
            assert_eq!(label(&p).as_deref(), Some("box"), "{}", p.id);
        }
    }

    #[test]
    fn forgotten_hosts_resolve_to_nothing() {
        assert_eq!(label(&profile("ssh:gone", LaunchKind::Ssh, CommandSpec::new("ssh"))), None);
        assert_eq!(label(&profile("tmux-native:ssh:gone:main", LaunchKind::Multiplexer, CommandSpec::default())), None);
    }

    #[test]
    fn local_and_wsl_profiles() {
        let local = |p: &LaunchProfile| {
            matches!(MuxTarget::of_profile(p, &MultiplexerSettings::default(), &provider()), Some(MuxTarget::Local))
        };
        assert!(local(&profile("shell:bash", LaunchKind::Shell, CommandSpec::new("/bin/bash"))));
        assert!(local(&profile("agent:claude", LaunchKind::Agent, CommandSpec::new("claude"))));
        assert!(local(&profile("mux:local:tmux:work", LaunchKind::Multiplexer, CommandSpec::new("tmux"))));
        if !cfg!(windows) {
            assert!(local(&profile("tmux-native:local:work", LaunchKind::Multiplexer, CommandSpec::default())));
        }

        let wsl = CommandSpec::new(r"C:\Windows\System32\wsl.exe").args(["-d", "Ubuntu"]);
        assert_eq!(label(&profile("shell:wsl", LaunchKind::Shell, wsl)).as_deref(), Some("WSL (Ubuntu)"));
        assert_eq!(
            label(&profile("shell:wsl", LaunchKind::Shell, CommandSpec::new("wsl.exe"))).as_deref(),
            Some("WSL")
        );
        assert_eq!(
            label(&profile("mux:wsl:tmux:work", LaunchKind::Multiplexer, CommandSpec::new("wsl.exe"))).as_deref(),
            Some("WSL")
        );
    }
}
