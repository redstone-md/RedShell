//! SSH hosts as launchable profiles.
//!
//! RedShell drives the system OpenSSH client (shipped with Windows 10+,
//! macOS and every Linux distribution). That keeps the binary tiny and gives
//! users all of OpenSSH for free: agents, FIDO keys, `ProxyJump`,
//! `ControlMaster`, certificates and their existing `~/.ssh/config`.

use redshell_core::settings::{MultiplexerKind, SshHost, SshSettings};
use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, LaunchProvider, Launchable};

use crate::mux::{Multiplexer, mux_for};
use crate::ssh_config;

/// One SSH destination.
#[derive(Debug, Clone)]
pub struct SshProfile {
    pub host: SshHost,
    pub program: String,
    pub keep_alive_secs: u32,
    /// Imported from `~/.ssh/config` (connect by alias, let ssh resolve it).
    pub from_config: bool,
}

impl SshProfile {
    /// `ssh` arguments up to and including the destination.
    pub fn base_args(&self, batch: bool) -> Vec<String> {
        let h = &self.host;
        let mut args = Vec::new();
        if let Some(port) = h.port.filter(|_| !self.from_config) {
            args.extend(["-p".into(), port.to_string()]);
        }
        if let Some(user) = h.user.as_ref().filter(|_| !self.from_config) {
            args.extend(["-l".into(), user.clone()]);
        }
        if let Some(id) = &h.identity_file {
            args.extend(["-i".into(), id.display().to_string()]);
        }
        if let Some(jump) = &h.jump_host {
            args.extend(["-J".into(), jump.clone()]);
        }
        if self.keep_alive_secs > 0 {
            args.extend(["-o".into(), format!("ServerAliveInterval={}", self.keep_alive_secs)]);
        }
        if batch {
            args.extend(["-o".into(), "BatchMode=yes".into(), "-o".into(), "ConnectTimeout=6".into()]);
        }
        args.extend(h.extra_args.iter().cloned());
        args.push(if self.from_config { h.name.clone() } else { h.host.clone() });
        args
    }

    /// Interactive command that runs `remote` (already shell-quoted) with a TTY.
    pub fn interactive(&self, remote: Option<String>) -> CommandSpec {
        let mut args = vec!["-t".to_owned()];
        args.extend(self.base_args(false));
        if let Some(r) = remote {
            args.push(r);
        }
        CommandSpec::new(&self.program).args(args)
    }

    /// Non-interactive command used for listing/killing remote sessions.
    pub fn batch(&self, remote: String) -> CommandSpec {
        let mut args = self.base_args(true);
        args.push(remote);
        CommandSpec::new(&self.program).args(args)
    }

    pub fn multiplexer(&self, default: MultiplexerKind) -> Box<dyn Multiplexer> {
        mux_for(self.host.multiplexer.unwrap_or(default))
    }
}

impl Launchable for SshProfile {
    fn id(&self) -> String {
        format!("ssh:{}", self.host.name)
    }
    fn name(&self) -> String {
        self.host.name.clone()
    }
    fn kind(&self) -> LaunchKind {
        LaunchKind::Ssh
    }
    fn description(&self) -> String {
        let h = &self.host;
        let target = if h.host.is_empty() { h.name.clone() } else { h.host.clone() };
        match &h.user {
            Some(u) => format!("{u}@{target}"),
            None => target,
        }
    }
    fn available(&self) -> bool {
        which::which(&self.program).is_ok()
    }
    fn command(&self) -> CommandSpec {
        let remote = self.host.attach_session.as_ref().map(|session| {
            let mux = self.multiplexer(MultiplexerKind::Tmux);
            crate::mux::shell_join(&mux.attach_or_create(session))
        });
        self.interactive(remote)
    }
}

/// All SSH hosts: explicit ones from settings plus `~/.ssh/config`.
pub struct SshProvider {
    profiles: Vec<SshProfile>,
}

impl SshProvider {
    pub fn new(settings: &SshSettings) -> Self {
        let mut profiles: Vec<SshProfile> = settings
            .hosts
            .iter()
            .map(|h| SshProfile {
                host: h.clone(),
                program: settings.program.clone(),
                keep_alive_secs: settings.keep_alive_secs,
                from_config: h.host.is_empty(),
            })
            .collect();
        if settings.import_ssh_config {
            for entry in ssh_config::load(settings.ssh_config_path.as_deref()) {
                if profiles.iter().any(|p| p.host.name == entry.alias) {
                    continue;
                }
                profiles.push(SshProfile {
                    host: SshHost {
                        name: entry.alias.clone(),
                        host: entry.hostname.unwrap_or_default(),
                        user: entry.user,
                        port: entry.port,
                        tags: vec!["ssh_config".into()],
                        ..Default::default()
                    },
                    program: settings.program.clone(),
                    keep_alive_secs: settings.keep_alive_secs,
                    from_config: true,
                });
            }
        }
        Self { profiles }
    }

    pub fn hosts(&self) -> &[SshProfile] {
        &self.profiles
    }

    pub fn find(&self, name: &str) -> Option<&SshProfile> {
        self.profiles.iter().find(|p| p.host.name == name)
    }
}

impl LaunchProvider for SshProvider {
    fn provider_name(&self) -> &str {
        "ssh"
    }
    fn profiles(&self) -> Vec<LaunchProfile> {
        self.profiles.iter().map(Launchable::to_profile).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_args() {
        let p = SshProfile {
            host: SshHost {
                name: "prod".into(),
                host: "prod.example.com".into(),
                user: Some("deploy".into()),
                port: Some(2222),
                attach_session: Some("main".into()),
                multiplexer: Some(MultiplexerKind::Tmux),
                ..Default::default()
            },
            program: "ssh".into(),
            keep_alive_secs: 0,
            from_config: false,
        };
        let cmd = p.command();
        assert_eq!(cmd.args, ["-t", "-p", "2222", "-l", "deploy", "prod.example.com", "tmux new-session -A -s main"]);
        assert_eq!(p.description(), "deploy@prod.example.com");
    }
}
