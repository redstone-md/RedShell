//! SSH hosts as launchable profiles.
//!
//! RedShell drives the system OpenSSH client (shipped with Windows 10+,
//! macOS and every Linux distribution). That keeps the binary tiny and gives
//! users all of OpenSSH for free: agents, FIDO keys, `ProxyJump`,
//! `ControlMaster`, certificates and their existing `~/.ssh/config`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use redshell_core::settings::{ForwardKind, MultiplexerKind, PortForward, SshHost, SshSettings};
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
    /// `ssh.ssh_config_path`: the config file ssh reads instead of
    /// `~/.ssh/config` (`-F`), so the aliases listed from it also resolve.
    pub config_file: Option<std::path::PathBuf>,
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
        if let Some(file) = &self.config_file {
            args.extend(["-F".into(), file.display().to_string()]);
        }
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

    /// Interactive command that runs `remote` (already shell-quoted) with a
    /// TTY, forwarding the ssh agent when the host asks for it.
    pub fn interactive(&self, remote: Option<String>) -> CommandSpec {
        let mut args = vec!["-t".to_owned()];
        if self.host.forward_agent {
            args.push("-A".into());
        }
        args.extend(self.base_args(&[]));
        if let Some(r) = remote {
            args.push(r);
        }
        CommandSpec::new(&self.program).args(args)
    }

    /// A tab's command that opens a login shell in the folder `dir`, through
    /// the same script as a startup command: a folder that is gone leaves
    /// the shell in the home folder.
    pub fn shell_in(&self, dir: &str) -> CommandSpec {
        self.interactive(Some(startup_script(&crate::mux::shell_join(&["cd".into(), dir.into()]), None)))
    }

    /// Non-interactive command used for listing/killing remote sessions.
    pub fn batch(&self, remote: String) -> CommandSpec {
        self.piped(remote, AskpassMode::Background)
    }

    /// A command without a terminal that runs `remote`, prompting as
    /// [`Self::unattended`] says.
    pub fn piped(&self, remote: String, mode: AskpassMode) -> CommandSpec {
        let (options, env) = self.unattended(mode);
        let mut args = self.base_args(options);
        args.push(remote);
        let mut spec = CommandSpec::new(&self.program).args(args);
        spec.env.extend(env);
        spec
    }

    /// The process that holds `forward` open for as long as it runs: no
    /// remote command (`-N`), gone as soon as the forward can't be set up,
    /// kept alive through idle stretches, and never sharing a connection
    /// with a tab (`ControlMaster`), so stopping it ends the forward. Its
    /// prompts go to RedShell's dialogs, as a tab's do.
    pub fn tunnel(&self, forward: &PortForward) -> CommandSpec {
        let keep_alive = self.background_keep_alive();
        let mut options = vec!["ExitOnForwardFailure=yes", "ControlMaster=no", "ControlPath=none"];
        options.extend(keep_alive.as_deref());
        let mut args = vec!["-N".to_owned()];
        args.extend(forward_args(forward));
        self.prompting(args, options, [])
    }

    /// The process that serves the host's files over SFTP (the `sftp`
    /// subsystem every OpenSSH server has) on its stdin and stdout, with the
    /// options the stock `sftp` client gives ssh: no forwards of any kind,
    /// no local command, and no remote command or terminal from the config.
    /// Kept alive like a tunnel, so a dead link ends it; its prompts go to
    /// RedShell's dialogs.
    pub fn sftp(&self) -> CommandSpec {
        let keep_alive = self.background_keep_alive();
        let mut options = vec![
            "ForwardX11=no",
            "ForwardAgent=no",
            "PermitLocalCommand=no",
            "ClearAllForwardings=yes",
            "ControlMaster=no",
            "RemoteCommand=none",
            "RequestTTY=no",
        ];
        options.extend(keep_alive.as_deref());
        self.prompting(vec!["-s".to_owned()], options, ["sftp".to_owned()])
    }

    /// A long-lived process without a terminal: `before` the host's
    /// arguments, `options` among them and `after` the destination, with
    /// prompts going to RedShell's dialogs.
    fn prompting(
        &self,
        before: Vec<String>,
        mut options: Vec<&str>,
        after: impl IntoIterator<Item = String>,
    ) -> CommandSpec {
        let (prompts, env) = self.unattended(AskpassMode::Interactive { pane: None });
        options.extend(prompts);
        let mut args = before;
        args.extend(self.base_args(&options));
        args.extend(after);
        let mut spec = CommandSpec::new(&self.program).args(args);
        spec.env.extend(env);
        spec
    }

    /// `ServerAliveInterval` for a process RedShell keeps open on its own,
    /// unless the host sets a keep-alive already: an idle connection would
    /// otherwise be dropped by the first NAT on the way, unnoticed.
    fn background_keep_alive(&self) -> Option<String> {
        (self.keep_alive_secs == 0).then(|| format!("ServerAliveInterval={BACKGROUND_KEEP_ALIVE_SECS}"))
    }

    /// The `-o` options and askpass environment of an ssh process without a
    /// terminal. With askpass, its prompts go to RedShell in `mode`;
    /// without, ssh never prompts (`BatchMode`). A background run that has
    /// no stored password turns password logins off, so polling never shows
    /// the server an empty password, and never tries keyboard-interactive
    /// (one-time codes).
    fn unattended(&self, mode: AskpassMode) -> (&'static [&'static str], BTreeMap<String, String>) {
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
        (options, grant.map(|g| g.env).unwrap_or_default())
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
    /// `ssh -t host`, joining the host's multiplexer session if it has one,
    /// after its startup command if it has one (see [`startup_script`]).
    fn command(&self) -> CommandSpec {
        let attach = self.host.attach_session.as_ref().map(|session| {
            let mux = self.multiplexer(MultiplexerKind::Tmux);
            crate::mux::shell_join(&mux.attach_or_create(session))
        });
        let startup = self.host.startup_command.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let remote = match startup {
            Some(command) => Some(startup_script(command, attach.as_deref())),
            None => attach,
        };
        self.interactive(remote)
    }
}

/// What the remote shell runs for a host with a startup `command`: the
/// command, then (`exec`) the multiplexer session `attach` joins, or else a
/// login shell, so the tab stays open once the command is done. The command
/// is shell code the user wrote and is passed as it is; a newline ends it,
/// which a trailing `&`, `;` or `# comment` can't swallow.
pub fn startup_script(command: &str, attach: Option<&str>) -> String {
    format!("{command}\nexec {}", attach.unwrap_or(r#""$SHELL" -l"#))
}

/// Seconds between keep-alives of a tunnel or a file browser's connection
/// when `ssh.keep_alive_secs` is 0.
const BACKGROUND_KEEP_ALIVE_SECS: u32 = 30;

/// ssh's flag and specification for `forward`: `-L 8080:db:5432`,
/// `-R 0.0.0.0:9000:localhost:3000`, `-D 1080`.
pub fn forward_args(forward: &PortForward) -> [String; 2] {
    let flag = match forward.kind {
        ForwardKind::Local => "-L",
        ForwardKind::Remote => "-R",
        ForwardKind::Dynamic => "-D",
    };
    let spec = match forward.target() {
        Some(target) => format!("{}:{target}", forward.bind()),
        None => forward.bind(),
    };
    [flag.to_owned(), spec]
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
            config_file: settings.ssh_config_path.clone(),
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
        let config_file = settings.ssh_config_path.as_ref().unwrap().display().to_string();
        assert_eq!(provider.find("other").unwrap().base_args(&[])[..2], ["-F".to_owned(), config_file]);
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

    fn web(host: SshHost) -> SshProfile {
        let host = SshHost { name: "web".into(), host: "w.example".into(), ..host };
        SshProfile { host, program: "ssh".into(), ..Default::default() }
    }

    #[test]
    fn the_agent_goes_only_to_the_hosts_tabs() {
        let p = web(SshHost { forward_agent: true, ..Default::default() });
        assert_eq!(p.command().args, ["-t", "-A", "w.example"]);
        assert!(!p.batch("ls".into()).args.contains(&"-A".to_owned()));
        assert!(!p.tunnel(&PortForward { bind_port: 1080, ..Default::default() }).args.contains(&"-A".to_owned()));
    }

    #[test]
    fn a_startup_command_runs_before_the_shell_or_the_session() {
        let remote = |host: SshHost| web(host).command().args.last().cloned().unwrap();
        let startup = |command: &str| SshHost { startup_command: Some(command.into()), ..Default::default() };
        assert_eq!(remote(startup(" cd /srv/app ")), "cd /srv/app\nexec \"$SHELL\" -l");
        // What would swallow a `;` leaves the newline alone.
        for command in ["htop &", "make;", "ls # a comment"] {
            assert_eq!(remote(startup(command)), format!("{command}\nexec \"$SHELL\" -l"));
        }
        let attach = SshHost { attach_session: Some("my work".into()), ..startup("cd /srv") };
        assert_eq!(remote(attach), "cd /srv\nexec tmux new-session -A -s 'my work'");
        assert_eq!(web(startup("  ")).command().args, ["-t", "w.example"]);
    }

    #[test]
    fn forwards_become_ssh_specifications() {
        let local = PortForward {
            bind_port: 8080,
            target_host: Some("db".into()),
            target_port: Some(5432),
            ..Default::default()
        };
        assert_eq!(forward_args(&local), ["-L", "8080:db:5432"]);
        let remote = PortForward { kind: ForwardKind::Remote, bind_address: Some("0.0.0.0".into()), ..local.clone() };
        assert_eq!(forward_args(&remote), ["-R", "0.0.0.0:8080:db:5432"]);
        let v6 = PortForward { bind_address: Some("::1".into()), target_host: Some("::1".into()), ..local };
        assert_eq!(forward_args(&v6), ["-L", "[::1]:8080:[::1]:5432"]);
        let socks = PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() };
        assert_eq!(forward_args(&socks), ["-D", "1080"]);
    }

    #[test]
    fn a_tunnel_holds_only_its_forward_and_shares_no_connection() {
        let socks = PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() };
        let mut p = web(SshHost { user: Some("me".into()), ..Default::default() });
        let spec = p.tunnel(&socks);
        let expected = [
            "-N",
            "-D",
            "1080",
            "-l",
            "me",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPath=none",
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=6",
            "w.example",
        ];
        assert_eq!(spec.args, expected);
        // The host's own keep-alive is not doubled.
        p.keep_alive_secs = 15;
        assert_eq!(p.tunnel(&socks).args.iter().filter(|a| a.starts_with("ServerAliveInterval")).count(), 1);
        // With askpass its prompts may ask the user, like a tab's.
        let askpass = Askpass(std::sync::Arc::new(FakeBroker { modern: true, password: false }));
        let p = SshProfile { askpass: Some(askpass), ..p };
        let spec = p.tunnel(&socks);
        assert!(!spec.args.contains(&"BatchMode=yes".to_owned()));
        assert_eq!(spec.env["REDSHELL_ASKPASS"], "t@w.example");
    }

    #[test]
    fn a_shell_can_start_in_a_folder() {
        let p = web(SshHost { forward_agent: true, ..Default::default() });
        let args = p.shell_in("/srv/my app").args;
        assert_eq!(args, ["-t", "-A", "w.example", "cd '/srv/my app'\nexec \"$SHELL\" -l"]);
    }

    #[test]
    fn sftp_runs_the_subsystem_without_forwards() {
        let p = web(SshHost { forward_agent: true, port: Some(2222), ..Default::default() });
        let spec = p.sftp();
        let (subsystem, args) = spec.args.split_last().unwrap();
        assert_eq!(subsystem, "sftp");
        assert_eq!(args[..3], ["-s", "-p", "2222"]);
        assert_eq!(args.last().unwrap(), "w.example");
        for option in ["ClearAllForwardings=yes", "ForwardAgent=no", "RemoteCommand=none", "ServerAliveInterval=30"] {
            assert!(args.contains(&option.to_owned()), "{option}");
        }
        assert!(!args.contains(&"-A".to_owned()));
        assert!(args.contains(&"BatchMode=yes".to_owned()), "without askpass ssh may not prompt");
        // With askpass its prompts go to RedShell's dialogs, as a tab's do.
        let askpass = Askpass(std::sync::Arc::new(FakeBroker { modern: true, password: false }));
        let spec = SshProfile { askpass: Some(askpass), ..p }.sftp();
        assert!(!spec.args.contains(&"BatchMode=yes".to_owned()));
        assert_eq!(spec.env["REDSHELL_ASKPASS"], "t@w.example");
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
