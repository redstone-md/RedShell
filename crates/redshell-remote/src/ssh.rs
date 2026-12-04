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

/// Where a host's settings come from, which decides how ssh is pointed at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostOrigin {
    /// A RedShell host with an address of its own: ssh gets every field.
    #[default]
    Settings,
    /// A RedShell host named after a `~/.ssh/config` alias (or without an
    /// address): ssh resolves the alias, and the fields set in RedShell are
    /// passed on top of it (the command line wins over the config file).
    Alias,
    /// Only listed in `~/.ssh/config`: ssh resolves everything, the fields
    /// read from the file are shown but not passed.
    Imported,
}

/// One SSH destination.
#[derive(Debug, Clone, Default)]
pub struct SshProfile {
    pub host: SshHost,
    pub program: String,
    pub keep_alive_secs: u32,
    pub origin: HostOrigin,
}

impl SshProfile {
    /// Whether ssh is given the host's name and resolves it from its config.
    pub fn connects_by_alias(&self) -> bool {
        self.origin != HostOrigin::Settings
    }

    /// `ssh` arguments up to and including the destination.
    pub fn base_args(&self, batch: bool) -> Vec<String> {
        let h = &self.host;
        let mut args = Vec::new();
        let explicit = self.origin != HostOrigin::Imported;
        if let Some(port) = h.port.filter(|_| explicit) {
            args.extend(["-p".into(), port.to_string()]);
        }
        if let Some(user) = h.user.as_ref().filter(|_| explicit) {
            args.extend(["-l".into(), user.clone()]);
        }
        if self.origin == HostOrigin::Alias && !h.host.is_empty() {
            args.extend(["-o".into(), format!("HostName={}", h.host)]);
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
        args.push(if self.connects_by_alias() { h.name.clone() } else { h.host.clone() });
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
        let aliases =
            if settings.import_ssh_config { ssh_config::load(settings.ssh_config_path.as_deref()) } else { Vec::new() };
        let profile = |host: SshHost, origin| SshProfile {
            host,
            program: settings.program.clone(),
            keep_alive_secs: settings.keep_alive_secs,
            origin,
        };
        let mut profiles: Vec<SshProfile> = settings
            .hosts
            .iter()
            .map(|h| {
                let alias = h.host.is_empty() || aliases.iter().any(|a| a.alias == h.name);
                profile(h.clone(), if alias { HostOrigin::Alias } else { HostOrigin::Settings })
            })
            .collect();
        for entry in aliases {
            if profiles.iter().any(|p| p.host.name == entry.alias) {
                continue;
            }
            let host = SshHost {
                name: entry.alias,
                host: entry.hostname.unwrap_or_default(),
                user: entry.user,
                port: entry.port,
                tags: vec!["ssh_config".into()],
                ..Default::default()
            };
            profiles.push(profile(host, HostOrigin::Imported));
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
            origin: HostOrigin::Settings,
        };
        let cmd = p.command();
        assert_eq!(cmd.args, ["-t", "-p", "2222", "-l", "deploy", "prod.example.com", "tmux new-session -A -s main"]);
        assert_eq!(p.description(), "deploy@prod.example.com");
    }

    fn args(host: SshHost, origin: HostOrigin) -> Vec<String> {
        SshProfile { host, program: "ssh".into(), keep_alive_secs: 0, origin }.base_args(false)
    }

    #[test]
    fn an_alias_keeps_the_config_and_layers_what_redshell_sets() {
        let host = SshHost {
            name: "box".into(),
            host: "10.0.0.5".into(),
            user: Some("me".into()),
            port: Some(2200),
            ..Default::default()
        };
        assert_eq!(args(host.clone(), HostOrigin::Settings), ["-p", "2200", "-l", "me", "10.0.0.5"]);
        assert_eq!(args(host.clone(), HostOrigin::Alias), ["-p", "2200", "-l", "me", "-o", "HostName=10.0.0.5", "box"]);
        assert_eq!(args(host, HostOrigin::Imported), ["box"]);
    }

    #[test]
    fn a_host_named_after_a_config_alias_connects_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::write(&config, "Host box\n  HostName 10.0.0.5\n  User me\n\nHost other\n  HostName o.example\n")
            .unwrap();
        let mut settings = SshSettings { ssh_config_path: Some(config), ..Default::default() };
        settings.hosts.push(SshHost { name: "box".into(), port: Some(2200), ..Default::default() });
        settings.hosts.push(SshHost { name: "web".into(), host: "w.example".into(), ..Default::default() });
        let provider = SshProvider::new(&settings);
        let origin = |name| provider.find(name).unwrap().origin;
        assert_eq!(origin("box"), HostOrigin::Alias);
        assert_eq!(origin("web"), HostOrigin::Settings);
        assert_eq!(origin("other"), HostOrigin::Imported);
        assert_eq!(provider.hosts().len(), 3);
    }
}
