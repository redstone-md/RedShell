//! Native tmux / GNU screen management.
//!
//! A [`Multiplexer`] knows the command lines of one multiplexer; a
//! [`MuxTarget`] knows *where* to run them (locally, through WSL on Windows,
//! or on a remote host over SSH). [`MuxClient`] combines the two, so every
//! feature (list, attach, create, kill, rename, windows) works identically on
//! every target.

use std::process::Command;

use redshell_core::settings::{MultiplexerKind, MultiplexerSettings, WindowsMuxBackend};
use redshell_core::{CommandSpec, LaunchKind, LaunchProfile};

use crate::session_ref::MuxRef;
use crate::ssh::{SshProfile, SshProvider};

/// A multiplexer session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxSession {
    pub name: String,
    pub windows: u32,
    pub attached: bool,
    /// Unix timestamp, when the multiplexer reports it.
    pub created: Option<i64>,
}

/// A tmux window inside a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxWindow {
    pub index: u32,
    pub name: String,
    pub active: bool,
    pub panes: u32,
}

/// Command vocabulary of one multiplexer. Each method returns argv
/// (program first).
pub trait Multiplexer: Send + Sync {
    fn kind(&self) -> MultiplexerKind;
    fn program(&self) -> &'static str;
    fn list_sessions(&self) -> Vec<String>;
    fn parse_sessions(&self, stdout: &str) -> Vec<MuxSession>;
    fn attach_or_create(&self, session: &str) -> Vec<String>;
    /// Attaches to an existing session; fails instead of creating one.
    fn attach(&self, session: &str) -> Vec<String>;
    fn create_detached(&self, session: &str) -> Vec<String>;
    fn kill(&self, session: &str) -> Vec<String>;
    fn rename(&self, from: &str, to: &str) -> Vec<String>;
    /// Windows are a tmux concept; screen returns `None`.
    fn list_windows(&self, _session: &str) -> Option<Vec<String>> {
        None
    }
    fn parse_windows(&self, _stdout: &str) -> Vec<MuxWindow> {
        Vec::new()
    }
    fn new_window(&self, _session: &str) -> Option<Vec<String>> {
        None
    }
    /// Sends literal text (plus Enter) to a session.
    fn send_line(&self, session: &str, line: &str) -> Vec<String>;
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

/// Field separator for tmux `-F` formats (tmux escapes control characters
/// such as tabs in format output, so a printable delimiter is used).
pub(crate) const SEP: &str = "|:|";

pub struct Tmux;

/// Exact-match session target. A bare `-t name` makes tmux fall back to
/// prefix and pattern matching, so killing `foo` would kill `foobar`.
pub(crate) fn exact_session(session: &str) -> String {
    format!("={session}")
}

/// Exact-match window/pane target for the session's current window.
fn exact_window(session: &str) -> String {
    format!("={session}:")
}

impl Multiplexer for Tmux {
    fn kind(&self) -> MultiplexerKind {
        MultiplexerKind::Tmux
    }
    fn program(&self) -> &'static str {
        "tmux"
    }
    fn list_sessions(&self) -> Vec<String> {
        argv(&[
            "tmux",
            "list-sessions",
            "-F",
            "#{session_name}|:|#{session_windows}|:|#{session_attached}|:|#{session_created}",
        ])
    }
    fn parse_sessions(&self, stdout: &str) -> Vec<MuxSession> {
        stdout
            .lines()
            .filter_map(|line| {
                let mut f = line.split(SEP);
                let name = f.next()?.trim();
                if name.is_empty() {
                    return None;
                }
                Some(MuxSession {
                    name: name.to_owned(),
                    windows: f.next().and_then(|v| v.trim().parse().ok()).unwrap_or(1),
                    attached: f.next().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0) > 0,
                    created: f.next().and_then(|v| v.trim().parse().ok()),
                })
            })
            .collect()
    }
    fn attach_or_create(&self, session: &str) -> Vec<String> {
        argv(&["tmux", "new-session", "-A", "-s", session])
    }
    fn attach(&self, session: &str) -> Vec<String> {
        argv(&["tmux", "attach-session", "-t", &exact_session(session)])
    }
    fn create_detached(&self, session: &str) -> Vec<String> {
        argv(&["tmux", "new-session", "-d", "-s", session])
    }
    fn kill(&self, session: &str) -> Vec<String> {
        argv(&["tmux", "kill-session", "-t", &exact_session(session)])
    }
    fn rename(&self, from: &str, to: &str) -> Vec<String> {
        argv(&["tmux", "rename-session", "-t", &exact_session(from), to])
    }
    fn list_windows(&self, session: &str) -> Option<Vec<String>> {
        Some(argv(&[
            "tmux",
            "list-windows",
            "-t",
            &exact_session(session),
            "-F",
            "#{window_index}|:|#{window_name}|:|#{window_active}|:|#{window_panes}",
        ]))
    }
    fn parse_windows(&self, stdout: &str) -> Vec<MuxWindow> {
        stdout
            .lines()
            .filter_map(|line| {
                // Window names may contain the separator; the fields around
                // the name are numeric, so split those off both ends.
                let (index, rest) = line.split_once(SEP)?;
                let mut f = rest.rsplitn(3, SEP);
                let panes = f.next()?;
                let active = f.next()?;
                Some(MuxWindow {
                    index: index.trim().parse().ok()?,
                    name: f.next()?.to_owned(),
                    active: active.trim() == "1",
                    panes: panes.trim().parse().unwrap_or(1),
                })
            })
            .collect()
    }
    fn new_window(&self, session: &str) -> Option<Vec<String>> {
        Some(argv(&["tmux", "new-window", "-t", &exact_window(session)]))
    }
    fn send_line(&self, session: &str, line: &str) -> Vec<String> {
        let target = exact_window(session);
        argv(&["tmux", "send-keys", "-t", &target, "-l", line, ";", "send-keys", "-t", &target, "Enter"])
    }
}

pub struct Screen;

impl Multiplexer for Screen {
    fn kind(&self) -> MultiplexerKind {
        MultiplexerKind::Screen
    }
    fn program(&self) -> &'static str {
        "screen"
    }
    fn list_sessions(&self) -> Vec<String> {
        argv(&["screen", "-ls"])
    }
    fn parse_sessions(&self, stdout: &str) -> Vec<MuxSession> {
        // "\t12345.work\t(01/02/2026 10:00:00 AM)\t(Detached)"
        stdout
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                let first = line.split_whitespace().next()?;
                let (pid, name) = first.split_once('.')?;
                pid.parse::<u32>().ok()?;
                // "(Attached)", "(Detached)", "(Multi, attached)", "(Multi, detached)".
                let lower = line.to_ascii_lowercase();
                Some(MuxSession {
                    name: name.to_owned(),
                    windows: 1,
                    attached: lower.contains("attached)") && !lower.contains("detached)"),
                    created: None,
                })
            })
            .collect()
    }
    fn attach_or_create(&self, session: &str) -> Vec<String> {
        // -x shares an attached session instead of stealing it; -RR creates if missing.
        argv(&["screen", "-xRR", "-S", session])
    }
    fn attach(&self, session: &str) -> Vec<String> {
        // screen has no exact-match syntax: a missing `work` attaches to a
        // single `work2` if one exists.
        argv(&["screen", "-x", session])
    }
    fn create_detached(&self, session: &str) -> Vec<String> {
        argv(&["screen", "-dmS", session])
    }
    fn kill(&self, session: &str) -> Vec<String> {
        argv(&["screen", "-S", session, "-X", "quit"])
    }
    fn rename(&self, from: &str, to: &str) -> Vec<String> {
        argv(&["screen", "-S", from, "-X", "sessionname", to])
    }
    fn send_line(&self, session: &str, line: &str) -> Vec<String> {
        argv(&["screen", "-S", session, "-X", "stuff", &format!("{line}\n")])
    }
}

pub fn mux_for(kind: MultiplexerKind) -> Box<dyn Multiplexer> {
    match kind {
        MultiplexerKind::Tmux => Box::new(Tmux),
        MultiplexerKind::Screen => Box::new(Screen),
    }
}

/// POSIX shell quoting of an argv (for commands sent over SSH or WSL).
pub fn shell_join(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            // `#` starts a comment and `{a,b}` brace-expands, so neither is safe
            // bare; zsh expands a leading `=` to a command path (`=vim`), which
            // would break tmux's exact-match targets.
            if !a.is_empty()
                && !a.starts_with('=')
                && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c))
            {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where multiplexer commands execute.
#[derive(Debug, Clone)]
pub enum MuxTarget {
    /// Directly on this machine.
    Local,
    /// Through WSL (`wsl.exe [-d distro] -e …`), the way to get tmux on Windows.
    Wsl { distribution: Option<String> },
    /// On a remote host over SSH.
    Remote(Box<SshProfile>),
}

impl MuxTarget {
    /// Resolves the local target for this platform and settings.
    pub fn local(settings: &MultiplexerSettings) -> Self {
        let wsl = Self::Wsl { distribution: settings.wsl_distribution.clone() };
        if !cfg!(windows) {
            return Self::Local;
        }
        match settings.windows_backend {
            WindowsMuxBackend::Native => Self::Local,
            WindowsMuxBackend::Wsl => wsl,
            WindowsMuxBackend::Auto => {
                let native = match settings.preferred {
                    MultiplexerKind::Tmux => "tmux",
                    MultiplexerKind::Screen => "screen",
                };
                if which::which(native).is_ok() { Self::Local } else { wsl }
            }
        }
    }

    /// Whether listing sessions is cheap enough to repeat from a background
    /// timer. Only local listings are: every `wsl.exe` call starts the WSL
    /// VM or keeps it from shutting down, and every SSH call opens a
    /// connection, so those targets are listed on the user's request.
    pub fn suits_polling(&self) -> bool {
        matches!(self, Self::Local)
    }

    pub fn label(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::Wsl { distribution: Some(d) } => format!("WSL ({d})"),
            Self::Wsl { distribution: None } => "WSL".into(),
            Self::Remote(p) => p.host.name.clone(),
        }
    }

    /// The target named by a profile id part (`local`, `wsl`,
    /// `wsl:<distribution>` or `ssh:<host>`), or `None` when its SSH host is
    /// no longer configured. Bare `wsl` uses the configured distribution.
    pub(crate) fn from_id_part(part: &str, settings: &MultiplexerSettings, ssh: &SshProvider) -> Option<Self> {
        Some(match part {
            "local" => Self::Local,
            "wsl" => Self::Wsl { distribution: settings.wsl_distribution.clone() },
            other => match other.strip_prefix("wsl:") {
                Some(distribution) => Self::Wsl { distribution: Some(distribution.to_owned()) },
                None => Self::Remote(Box::new(ssh.find(other.strip_prefix("ssh:")?)?.clone())),
            },
        })
    }

    fn id_part(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::Wsl { distribution: Some(d) } => format!("wsl:{d}"),
            Self::Wsl { distribution: None } => "wsl".into(),
            Self::Remote(p) => format!("ssh:{}", p.host.name),
        }
    }

    fn wsl_prefix(distribution: &Option<String>) -> Vec<String> {
        let mut v = vec!["wsl.exe".to_owned()];
        if let Some(d) = distribution {
            v.extend(["-d".into(), d.clone()]);
        }
        v.push("-e".into());
        v
    }

    /// Spec for an interactive (PTY) invocation.
    pub fn interactive(&self, argv: Vec<String>) -> CommandSpec {
        match self {
            Self::Local => CommandSpec::new(&argv[0]).args(argv[1..].iter().cloned()),
            Self::Wsl { distribution } => {
                let mut full = Self::wsl_prefix(distribution);
                full.extend(argv);
                CommandSpec::new(&full[0]).args(full[1..].iter().cloned())
            }
            Self::Remote(ssh) => ssh.interactive(Some(shell_join(&argv))),
        }
    }

    /// Spec for a one-shot command whose output we parse.
    pub fn batch(&self, argv: Vec<String>) -> CommandSpec {
        match self {
            Self::Remote(ssh) => ssh.batch(shell_join(&argv)),
            _ => self.interactive(argv),
        }
    }
}

/// A process for a one-shot `spec`, without a console window on Windows.
pub(crate) fn batch_command(spec: &CommandSpec) -> Command {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).envs(&spec.env);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Runs a batch command and returns stdout (non-zero exit is tolerated:
/// `screen -ls` exits 1 when sessions exist, `tmux ls` exits 1 when none do).
fn run(spec: &CommandSpec) -> anyhow::Result<String> {
    let out = batch_command(spec)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("`{}`: {e}", spec.program))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() && stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let benign = ["no server running", "No Sockets found", "error connecting", "no sessions"];
        if benign.iter().any(|b| stderr.contains(b)) {
            return Ok(String::new());
        }
        anyhow::bail!("{}", stderr.trim());
    }
    Ok(stdout)
}

/// High-level multiplexer operations against one target.
pub struct MuxClient {
    pub target: MuxTarget,
    pub mux: Box<dyn Multiplexer>,
}

impl MuxClient {
    pub fn new(target: MuxTarget, kind: MultiplexerKind) -> Self {
        Self { target, mux: mux_for(kind) }
    }

    /// Whether the multiplexer binary is reachable (local targets only;
    /// remote availability is discovered by listing).
    pub fn locally_available(&self) -> bool {
        match &self.target {
            MuxTarget::Local => which::which(self.mux.program()).is_ok(),
            MuxTarget::Wsl { .. } => which::which("wsl.exe").is_ok(),
            MuxTarget::Remote(_) => true,
        }
    }

    /// Blocking; call from a background thread.
    pub fn sessions(&self) -> anyhow::Result<Vec<MuxSession>> {
        let out = run(&self.target.batch(self.mux.list_sessions()))?;
        Ok(self.mux.parse_sessions(&out))
    }

    pub fn windows(&self, session: &str) -> anyhow::Result<Vec<MuxWindow>> {
        let Some(cmd) = self.mux.list_windows(session) else { return Ok(Vec::new()) };
        Ok(self.mux.parse_windows(&run(&self.target.batch(cmd))?))
    }

    pub fn create_detached(&self, session: &str) -> anyhow::Result<()> {
        run(&self.target.batch(self.mux.create_detached(session))).map(drop)
    }

    pub fn kill(&self, session: &str) -> anyhow::Result<()> {
        run(&self.target.batch(self.mux.kill(session))).map(drop)
    }

    pub fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        run(&self.target.batch(self.mux.rename(from, to))).map(drop)
    }

    pub fn new_window(&self, session: &str) -> anyhow::Result<()> {
        match self.mux.new_window(session) {
            Some(cmd) => run(&self.target.batch(cmd)).map(drop),
            None => anyhow::bail!("{} has no windows API", self.mux.program()),
        }
    }

    pub fn send_line(&self, session: &str, line: &str) -> anyhow::Result<()> {
        run(&self.target.batch(self.mux.send_line(session, line))).map(drop)
    }

    /// A tab profile that attaches to (or creates) `session`.
    pub fn attach_profile(&self, session: &str) -> LaunchProfile {
        self.profile(session, self.mux.attach_or_create(session))
    }

    /// Like [`Self::attach_profile`], but the tab fails instead of creating
    /// `session` when it no longer exists (restored tabs).
    pub fn reattach_profile(&self, session: &str) -> LaunchProfile {
        self.profile(session, self.mux.attach(session))
    }

    fn profile(&self, session: &str, argv: Vec<String>) -> LaunchProfile {
        let id = MuxRef { target: self.target.id_part(), kind: self.mux.kind(), session: session.to_owned() };
        LaunchProfile {
            id: id.to_string(),
            name: format!("{session} · {}", self.target.label()),
            kind: LaunchKind::Multiplexer,
            description: format!("{} session on {}", self.mux.program(), self.target.label()),
            available: true,
            command: self.target.interactive(argv),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_targets_are_polled() {
        assert!(MuxTarget::Local.suits_polling());
        assert!(!MuxTarget::Wsl { distribution: None }.suits_polling());
        let ssh =
            SshProfile { host: Default::default(), program: "ssh".into(), keep_alive_secs: 0, from_config: false };
        assert!(!MuxTarget::Remote(Box::new(ssh)).suits_polling());
    }

    #[test]
    fn tmux_parse() {
        let out = "main|:|3|:|1|:|1700000000\nscratch|:|1|:|0|:|1700000100\n";
        let s = Tmux.parse_sessions(out);
        assert_eq!(s.len(), 2);
        assert!(s[0].attached);
        assert_eq!(s[0].windows, 3);
        assert_eq!(s[1].created, Some(1_700_000_100));
        let w = Tmux.parse_windows("0|:|zsh|:|1|:|2\n1|:|vim|:|0|:|1\n");
        assert_eq!(w[0], MuxWindow { index: 0, name: "zsh".into(), active: true, panes: 2 });
    }

    #[test]
    fn screen_parse() {
        let out = "There are screens on:\n\t4242.work\t(Detached)\n\t99.build\t(01/02/26 10:00:00)\t(Attached)\n2 Sockets in /run/screen/S-u.\n";
        let s = Screen.parse_sessions(out);
        assert_eq!(s.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["work", "build"]);
        assert!(s[1].attached && !s[0].attached);
    }

    #[test]
    fn parsing_edge_cases() {
        let w = Tmux.parse_windows("3|:|logs |:| prod|:|0|:|4\n");
        assert_eq!(w, [MuxWindow { index: 3, name: "logs |:| prod".into(), active: false, panes: 4 }]);
        let out = "There are screens on:\n\t1234.my.dotted.name\t(Multi, attached)\n\t77.solo\t(Multi, detached)\n\t88.x\t(Attached)\n3 Sockets in /run/screen/S-u.\n";
        let s = Screen.parse_sessions(out);
        assert_eq!(
            s.iter().map(|x| (x.name.as_str(), x.attached)).collect::<Vec<_>>(),
            [("my.dotted.name", true), ("solo", false), ("x", true)]
        );
        assert!(Screen.parse_sessions("No Sockets found in /run/screen/S-u.\n").is_empty());
    }

    #[test]
    fn tmux_targets_are_exact() {
        assert_eq!(Tmux.kill("foo"), ["tmux", "kill-session", "-t", "=foo"]);
        assert_eq!(Tmux.rename("a", "b"), ["tmux", "rename-session", "-t", "=a", "b"]);
        assert_eq!(Tmux.new_window("a").unwrap(), ["tmux", "new-window", "-t", "=a:"]);
        assert_eq!(Tmux.attach("foo"), ["tmux", "attach-session", "-t", "=foo"]);
    }

    #[test]
    fn shell_join_quotes_comment_and_brace_chars() {
        let args: Vec<String> = ["tmux", "new-session", "-s", "#1", "{a,b}", "it's", ""].map(String::from).into();
        assert_eq!(shell_join(&args), r"tmux new-session -s '#1' '{a,b}' 'it'\''s' ''");
    }

    #[test]
    fn shell_join_quotes_leading_equals() {
        assert_eq!(shell_join(&Tmux.attach("vim")), "tmux attach-session -t '=vim'");
        assert_eq!(shell_join(&Tmux.new_window("a").unwrap()), "tmux new-window -t '=a:'");
        assert_eq!(shell_join(&["a=b".to_owned()]), "a=b");
    }

    #[test]
    fn wsl_targets_keep_their_distribution() {
        let ssh = SshProvider::new(&Default::default());
        let settings = MultiplexerSettings { wsl_distribution: Some("Debian".into()), ..Default::default() };
        let restore = |target: MuxTarget| {
            let id = MuxClient::new(target, MultiplexerKind::Tmux).reattach_profile("main").id;
            let part = MuxRef::parse(&id).unwrap().target;
            match MuxTarget::from_id_part(&part, &settings, &ssh) {
                Some(MuxTarget::Wsl { distribution }) => distribution,
                other => panic!("{id}: {other:?}"),
            }
        };
        assert_eq!(restore(MuxTarget::Wsl { distribution: Some("Ubuntu".into()) }).as_deref(), Some("Ubuntu"));
        // Ids without a distribution follow the current setting.
        assert_eq!(restore(MuxTarget::Wsl { distribution: None }).as_deref(), Some("Debian"));
    }

    #[test]
    fn wsl_and_remote_specs() {
        let wsl = MuxTarget::Wsl { distribution: Some("Ubuntu".into()) };
        let spec = wsl.interactive(Tmux.attach_or_create("main"));
        assert_eq!(spec.program, "wsl.exe");
        assert_eq!(spec.args, ["-d", "Ubuntu", "-e", "tmux", "new-session", "-A", "-s", "main"]);
        assert_eq!(shell_join(&Tmux.attach_or_create("a b")), "tmux new-session -A -s 'a b'");
    }

    #[cfg(unix)]
    #[test]
    fn local_tmux_roundtrip_if_installed() {
        if which::which("tmux").is_err() {
            return;
        }
        let _live = crate::LIVE_TMUX.lock();
        let client = MuxClient::new(MuxTarget::Local, MultiplexerKind::Tmux);
        let name = format!("redshell-test-{}", std::process::id());
        let longer = format!("{name}-longer");
        // `longer` stays alive until the end: killing a server's last session
        // makes it exit, and starting a session while it is still exiting
        // fails with "server exited unexpectedly".
        client.create_detached(&longer).unwrap();
        client.create_detached(&name).unwrap();
        // Killing a session that no longer exists must not hit one sharing its prefix.
        client.kill(&name).unwrap();
        assert!(client.kill(&name).is_err());
        assert!(client.sessions().unwrap().iter().any(|s| s.name == longer));
        client.create_detached(&name).unwrap();
        assert!(client.sessions().unwrap().iter().any(|s| s.name == name));
        assert!(!client.windows(&name).unwrap().is_empty());
        client.kill(&name).unwrap();
        assert!(!client.sessions().unwrap().iter().any(|s| s.name == name));
        client.kill(&longer).unwrap();
    }
}
