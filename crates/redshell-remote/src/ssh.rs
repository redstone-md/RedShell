//! SSH hosts as launchable profiles.
//!
//! RedShell drives the system OpenSSH client (shipped with Windows 10+,
//! macOS and every Linux distribution). That keeps the binary tiny and gives
//! users all of OpenSSH for free: agents, FIDO keys, `ProxyJump`,
//! `ControlMaster`, certificates and their existing `~/.ssh/config`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use redshell_core::settings::{MultiplexerKind, SshHost, SshSettings};
use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, LaunchProvider, Launchable, SessionId};

use crate::askpass::{Askpass, AskpassMode, AskpassTarget};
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
    /// The HostName `~/.ssh/config` gives an alias host without an address.
    pub config_hostname: Option<String>,
    /// Answers ssh's prompts when `ssh.askpass` is on.
    pub askpass: Option<Askpass>,
}

impl SshProfile {
    /// Whether ssh is given the host's name and resolves it from its config.
    pub fn connects_by_alias(&self) -> bool {
        self.origin != HostOrigin::Settings
    }

    /// `ssh` arguments up to and including the destination, with `options`
    /// as `-o` flags.
    fn base_args(&self, options: &[&str]) -> Vec<String> {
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
        for option in options {
            args.extend(["-o".into(), (*option).to_owned()]);
        }
        args.extend(h.extra_args.iter().cloned());
        args.push(if self.connects_by_alias() { h.name.clone() } else { h.host.clone() });
        args
    }

    /// Interactive command that runs `remote` (already shell-quoted) with a TTY.
    pub fn interactive(&self, remote: Option<String>) -> CommandSpec {
        let mut args = vec!["-t".to_owned()];
        args.extend(self.base_args(&[]));
        if let Some(r) = remote {
            args.push(r);
        }
        CommandSpec::new(&self.program).args(args)
    }

    /// Non-interactive command used for listing/killing remote sessions.
    pub fn batch(&self, remote: String) -> CommandSpec {
        self.piped(remote, AskpassMode::Background)
    }

    /// A command without a terminal that runs `remote`. With askpass, its
    /// prompts go to RedShell in `mode`; without, ssh never prompts
    /// (`BatchMode`). A background run that has no stored password turns
    /// password logins off, so polling never shows the server an empty
    /// password, and never tries keyboard-interactive (one-time codes).
    pub fn piped(&self, remote: String, mode: AskpassMode) -> CommandSpec {
        let grant = self.askpass.as_ref().and_then(|a| a.0.grant(&self.program, &self.askpass_target(), mode));
        let options: &[&str] = match (&grant, mode) {
            (None, _) => &["BatchMode=yes", "ConnectTimeout=6"],
            (Some(_), AskpassMode::Interactive { .. }) => &["ConnectTimeout=6"],
            (Some(g), AskpassMode::Background) if g.password => {
                &["KbdInteractiveAuthentication=no", "NumberOfPasswordPrompts=1", "ConnectTimeout=6"]
            }
            (Some(_), AskpassMode::Background) => &[
                "PasswordAuthentication=no",
                "KbdInteractiveAuthentication=no",
                "NumberOfPasswordPrompts=1",
                "ConnectTimeout=6",
            ],
        };
        let mut args = self.base_args(options);
        args.push(remote);
        let mut spec = CommandSpec::new(&self.program).args(args);
        spec.env.extend(grant.map(|g| g.env).unwrap_or_default());
        spec
    }

    /// The askpass environment for the tab `pane` running this host's `ssh`
    /// (added at spawn time, never saved with the tab).
    pub fn askpass_env(&self, pane: SessionId) -> Option<BTreeMap<String, String>> {
        let askpass = self.askpass.as_ref()?;
        let mode = AskpassMode::Interactive { pane: Some(pane) };
        Some(askpass.0.grant(&self.program, &self.askpass_target(), mode)?.env)
    }

    /// Reports how a process built by [`Self::piped`] ended; `denied` when
    /// the server refused the login.
    pub fn finished(&self, spec: &CommandSpec, denied: bool) {
        if let Some(askpass) = &self.askpass {
            askpass.0.finished(&spec.env, denied);
        }
    }

    /// Who ssh is pointed at, as its prompts will name it.
    pub fn askpass_target(&self) -> AskpassTarget {
        let h = &self.host;
        let address = match (&h.host, &self.config_hostname) {
            (host, _) if !host.is_empty() => host.clone(),
            (_, Some(configured)) if !configured.contains('%') => configured.clone(),
            _ => h.name.clone(),
        };
        AskpassTarget {
            host: h.name.clone(),
            user: h.user.clone(),
            address,
            identity: self.identity_path().map(|p| p.display().to_string()),
        }
    }

    /// The host's key file with `~` expanded, as ssh reads it.
    pub fn identity_path(&self) -> Option<PathBuf> {
        // Joined component by component, so the separators are the platform's
        // whichever ones the setting used.
        self.host.identity_file.as_ref().map(|path| match (path.strip_prefix("~"), dirs::home_dir()) {
            (Ok(rest), Some(home)) => rest.components().fold(home, |dir, part| dir.join(part)),
            _ => path.clone(),
        })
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
    /// Lets every host's ssh processes ask RedShell for passwords,
    /// passphrases and host key confirmations.
    pub fn with_askpass(mut self, askpass: Option<Askpass>) -> Self {
        for profile in &mut self.profiles {
            profile.askpass.clone_from(&askpass);
        }
        self
    }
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
            ..Default::default()
        };
        let mut profiles: Vec<SshProfile> = settings
            .hosts
            .iter()
            .map(|h| {
                let entry = aliases.iter().find(|a| a.alias == h.name);
                let alias = h.host.is_empty() || entry.is_some();
                let mut p = profile(h.clone(), if alias { HostOrigin::Alias } else { HostOrigin::Settings });
                p.config_hostname = entry.and_then(|e| e.hostname.clone());
                p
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
            ..Default::default()
        };
        let cmd = p.command();
        assert_eq!(cmd.args, ["-t", "-p", "2222", "-l", "deploy", "prod.example.com", "tmux new-session -A -s main"]);
        assert_eq!(p.description(), "deploy@prod.example.com");
    }

    fn args(host: SshHost, origin: HostOrigin) -> Vec<String> {
        SshProfile { host, program: "ssh".into(), origin, ..Default::default() }.base_args(&[])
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
        assert_eq!(provider.find("box").unwrap().askpass_target().address, "10.0.0.5");
    }

    /// Grants askpass to ssh 8.4+ only, with or without a stored password.
    struct FakeBroker {
        modern: bool,
        password: bool,
    }

    impl crate::askpass::AskpassBroker for FakeBroker {
        fn grant(&self, _: &str, target: &AskpassTarget, _: AskpassMode) -> Option<crate::AskpassGrant> {
            let env = BTreeMap::from([("REDSHELL_ASKPASS".to_owned(), format!("t@{}", target.address))]);
            self.modern.then_some(crate::AskpassGrant { env, password: self.password })
        }
        fn finished(&self, _: &BTreeMap<String, String>, _: bool) {}
    }

    fn piped(modern: bool, password: bool, mode: AskpassMode) -> CommandSpec {
        let host = SshHost { name: "box".into(), host: "b.example".into(), ..Default::default() };
        let askpass = Askpass(std::sync::Arc::new(FakeBroker { modern, password }));
        SshProfile { host, program: "ssh".into(), askpass: Some(askpass), ..Default::default() }
            .piped("ls".into(), mode)
    }

    fn options(spec: &CommandSpec) -> Vec<&str> {
        spec.args.iter().skip(1).step_by(2).map(String::as_str).take_while(|o| o.contains('=')).collect()
    }

    #[test]
    fn background_runs_let_askpass_answer_only_with_a_new_enough_ssh() {
        let old = piped(false, true, AskpassMode::Background);
        assert_eq!(old.args, ["-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "b.example", "ls"]);
        assert!(old.env.is_empty());

        let with_password = piped(true, true, AskpassMode::Background);
        assert_eq!(
            options(&with_password),
            ["KbdInteractiveAuthentication=no", "NumberOfPasswordPrompts=1", "ConnectTimeout=6"]
        );
        assert_eq!(with_password.env["REDSHELL_ASKPASS"], "t@b.example");
        let keys_only = piped(true, false, AskpassMode::Background);
        assert_eq!(options(&keys_only)[..2], ["PasswordAuthentication=no", "KbdInteractiveAuthentication=no"]);

        let attach = piped(true, false, AskpassMode::Interactive { pane: None });
        assert_eq!(attach.args, ["-o", "ConnectTimeout=6", "b.example", "ls"]);
    }

    #[test]
    fn askpass_targets_name_the_host_as_ssh_prompts_will() {
        let mut p = SshProfile { host: SshHost { name: "box".into(), ..Default::default() }, ..Default::default() };
        assert_eq!(p.askpass_target().address, "box");
        p.config_hostname = Some("10.0.0.5".into());
        assert_eq!(p.askpass_target().address, "10.0.0.5");
        p.host.host = "box.example".into();
        p.host.user = Some("me".into());
        p.host.identity_file = Some("~/.ssh/id_box".into());
        let target = p.askpass_target();
        assert_eq!((target.address.as_str(), target.user.as_deref()), ("box.example", Some("me")));
        let home = dirs::home_dir().unwrap();
        assert_eq!(target.identity, Some(home.join(".ssh").join("id_box").display().to_string()));
    }
}
