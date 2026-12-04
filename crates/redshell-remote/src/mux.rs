//! Native tmux / GNU screen management.
//!
//! A [`Multiplexer`] knows the command lines of one multiplexer; a
//! [`MuxTarget`] knows *where* to run them (locally, through WSL on Windows,
//! or on a remote host over SSH). [`MuxClient`] combines the two, so every
//! feature (list, attach, create, kill, rename, windows) works identically on
//! every target.

use std::fmt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use redshell_core::settings::{MultiplexerKind, MultiplexerSettings, WindowsMuxBackend};
use redshell_core::{CommandSpec, LaunchKind, LaunchProfile};

use crate::askpass::AskpassMode;
use crate::process::{batch_command, failure_reason, login_denied, read_to_end, wait_until};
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

/// A session and its windows, as [`MuxClient::snapshot`] lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxListing {
    pub session: MuxSession,
    /// Empty for screen, which has no windows to list.
    pub windows: Vec<MuxWindow>,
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
    /// Lists every session with its windows in one invocation, so a remote
    /// target costs one connection. Without windows (screen) this is
    /// [`Self::list_sessions`].
    fn list_all(&self) -> Vec<String> {
        self.list_sessions()
    }
    fn parse_all(&self, stdout: &str) -> Vec<MuxListing> {
        self.parse_sessions(stdout).into_iter().map(|session| MuxListing { session, windows: Vec::new() }).collect()
    }
    /// Windows are a tmux concept; screen returns `None`.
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

/// Line tags of [`Tmux::list_all`]: its sessions, then all their windows.
const SESSION_LINE: &str = "S|:|";
const WINDOW_LINE: &str = "W|:|";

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
    /// One tmux client runs both listings (`;` chains commands), so no
    /// shell is needed on the target. Names come last on each line: they
    /// are the only fields that may contain the separator.
    fn list_all(&self) -> Vec<String> {
        argv(&[
            "tmux",
            "list-sessions",
            "-F",
            "S|:|#{session_id}|:|#{session_windows}|:|#{session_attached}|:|#{session_created}|:|#{session_name}",
            ";",
            "list-windows",
            "-a",
            "-F",
            "W|:|#{session_id}|:|#{window_index}|:|#{window_active}|:|#{window_panes}|:|#{window_name}",
        ])
    }
    fn parse_all(&self, stdout: &str) -> Vec<MuxListing> {
        let mut ids = Vec::new();
        let mut listings: Vec<MuxListing> = Vec::new();
        for line in stdout.lines() {
            if let Some(rest) = line.strip_prefix(SESSION_LINE) {
                let fields: Vec<&str> = rest.splitn(5, SEP).collect();
                let [id, windows, attached, created, name] = fields[..] else { continue };
                ids.push(id);
                let session = MuxSession {
                    name: name.to_owned(),
                    windows: windows.parse().unwrap_or(1),
                    attached: attached.parse::<u32>().unwrap_or(0) > 0,
                    created: created.parse().ok(),
                };
                listings.push(MuxListing { session, windows: Vec::new() });
            } else if let Some(rest) = line.strip_prefix(WINDOW_LINE) {
                let fields: Vec<&str> = rest.splitn(5, SEP).collect();
                let [id, index, active, panes, name] = fields[..] else { continue };
                let (Some(at), Ok(index)) = (ids.iter().position(|s| *s == id), index.parse()) else { continue };
                listings[at].windows.push(MuxWindow {
                    index,
                    name: name.to_owned(),
                    active: active == "1",
                    panes: panes.parse().unwrap_or(1),
                });
            }
        }
        listings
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

    /// How often a background timer may list this target's sessions, or
    /// `None` when they are listed only on the user's request. Local
    /// listings are cheap. Each listing on an SSH host opens a connection,
    /// so a host is polled rarely and only while it is `in_use` (a tab is
    /// open on it). WSL is never polled: every `wsl.exe` call starts the
    /// WSL VM or keeps it from shutting down.
    pub fn poll_interval(&self, in_use: bool) -> Option<Duration> {
        match self {
            Self::Local => Some(Duration::from_secs(10)),
            Self::Remote(_) => in_use.then_some(Duration::from_secs(60)),
            Self::Wsl { .. } => None,
        }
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
        self.piped(argv, AskpassMode::Background)
    }

    /// Spec for a command without a terminal; on an SSH host its prompts go
    /// to RedShell in `mode` (see [`SshProfile::piped`]).
    pub fn piped(&self, argv: Vec<String>, mode: AskpassMode) -> CommandSpec {
        match self {
            Self::Remote(ssh) => ssh.piped(shell_join(&argv), mode),
            _ => self.interactive(argv),
        }
    }

    /// Reports how a process built by [`Self::piped`] ended, so a stored
    /// password the host refused is not sent again.
    pub(crate) fn finished(&self, spec: &CommandSpec, stderr: &str) {
        if let Self::Remote(ssh) = self {
            ssh.finished(spec, login_denied(stderr));
        }
    }
}

/// How long a batch command may take in all (say, an SSH host that accepts
/// the connection and then stalls) before its process is killed.
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);

/// The multiplexer is not installed where its command ran: the shell there
/// exited with 127 ("command not found").
#[derive(Debug)]
pub struct NotInstalled(pub String);

impl fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotInstalled {}

/// Whether a failed listing only means there is nothing to list: no tmux
/// server ("no server running", or "error connecting" when tmux never ran
/// there) or no screen sessions.
fn nothing_running(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    ["no server running", "no sockets found", "error connecting", "no sessions"].iter().any(|b| stderr.contains(b))
}

/// Runs `argv` on `target` as a batch command and returns stdout.
fn run_on(target: &MuxTarget, argv: Vec<String>) -> anyhow::Result<String> {
    let spec = target.batch(argv);
    run(&spec, |stderr| target.finished(&spec, stderr))
}

/// Runs a batch command and returns stdout (non-zero exit is tolerated:
/// `screen -ls` exits 1 when sessions exist, `tmux ls` exits 1 when none do).
/// `ended` sees its stderr.
fn run(spec: &CommandSpec, ended: impl FnOnce(&str)) -> anyhow::Result<String> {
    let mut child = batch_command(spec)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("`{}`: {e}", spec.program))?;
    let (stdout, stderr) = (read_to_end(child.stdout.take()), read_to_end(child.stderr.take()));
    let status = wait_until(&mut child, Instant::now() + BATCH_TIMEOUT)?;
    let stdout = String::from_utf8_lossy(&stdout.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    ended(&stderr);
    if !status.success() && stdout.trim().is_empty() {
        if nothing_running(&stderr) {
            return Ok(String::new());
        }
        let reason = failure_reason(&stderr, &format!("`{}` failed ({status})", spec.program));
        if status.code() == Some(127) {
            return Err(NotInstalled(reason).into());
        }
        anyhow::bail!("{reason}");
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
        let out = run_on(&self.target, self.mux.list_sessions())?;
        Ok(self.mux.parse_sessions(&out))
    }

    /// Every session with its windows, in one invocation (one connection to
    /// an SSH host). Blocking; call from a background thread.
    pub fn snapshot(&self) -> anyhow::Result<Vec<MuxListing>> {
        let out = run_on(&self.target, self.mux.list_all())?;
        Ok(self.mux.parse_all(&out))
    }

    pub fn create_detached(&self, session: &str) -> anyhow::Result<()> {
        run_on(&self.target, self.mux.create_detached(session)).map(drop)
    }

    pub fn kill(&self, session: &str) -> anyhow::Result<()> {
        run_on(&self.target, self.mux.kill(session)).map(drop)
    }

    pub fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        run_on(&self.target, self.mux.rename(from, to)).map(drop)
    }

    pub fn new_window(&self, session: &str) -> anyhow::Result<()> {
        match self.mux.new_window(session) {
            Some(cmd) => run_on(&self.target, cmd).map(drop),
            None => anyhow::bail!("{} has no windows API", self.mux.program()),
        }
    }

    pub fn send_line(&self, session: &str, line: &str) -> anyhow::Result<()> {
        run_on(&self.target, self.mux.send_line(session, line)).map(drop)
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
    fn hosts_are_polled_only_while_in_use_and_wsl_never() {
        assert_eq!(MuxTarget::Local.poll_interval(false), Some(Duration::from_secs(10)));
        assert_eq!(MuxTarget::Wsl { distribution: None }.poll_interval(true), None);
        let ssh = SshProfile { program: "ssh".into(), ..Default::default() };
        let remote = MuxTarget::Remote(Box::new(ssh));
        assert_eq!(remote.poll_interval(true), Some(Duration::from_secs(60)));
        assert_eq!(remote.poll_interval(false), None);
    }

    #[test]
    fn tmux_parse() {
        let out = "main|:|3|:|1|:|1700000000\nscratch|:|1|:|0|:|1700000100\n";
        let s = Tmux.parse_sessions(out);
        assert_eq!(s.len(), 2);
        assert!(s[0].attached);
        assert_eq!(s[0].windows, 3);
        assert_eq!(s[1].created, Some(1_700_000_100));
    }

    /// Captured from tmux 3.5a: a session created as `a:b.c` (tmux turns
    /// `:` and `.` into `_`), one with spaces, and window names holding
    /// `: ` and the separator.
    #[test]
    fn tmux_snapshot_groups_windows_by_session() {
        let out = concat!(
            "S|:|$2|:|1|:|0|:|1796145889|:|S|_|weird\n",
            "S|:|$1|:|1|:|1|:|1796145889|:|a_b_c\n",
            "S|:|$0|:|2|:|0|:|1796145889|:|my work\n",
            "W|:|$2|:|0|:|1|:|1|:|bash\n",
            "W|:|$1|:|0|:|1|:|1|:|bash\n",
            "W|:|$0|:|0|:|0|:|1|:|logs |:| prod\n",
            "W|:|$0|:|1|:|1|:|3|:|vim: main.rs\n",
        );
        let all = Tmux.parse_all(out);
        let names: Vec<_> = all.iter().map(|l| l.session.name.as_str()).collect();
        assert_eq!(names, ["S|_|weird", "a_b_c", "my work"]);
        assert!(all[1].session.attached && !all[2].session.attached);
        assert_eq!((all[2].session.windows, all[2].session.created), (2, Some(1_796_145_889)));
        assert_eq!(
            all[2].windows,
            [
                MuxWindow { index: 0, name: "logs |:| prod".into(), active: false, panes: 1 },
                MuxWindow { index: 1, name: "vim: main.rs".into(), active: true, panes: 3 },
            ]
        );
        assert_eq!(all[0].windows.len(), 1);
        assert!(Tmux.parse_all("").is_empty());
    }

    #[test]
    fn screen_snapshot_lists_sessions_without_windows() {
        let all = Screen.parse_all("There are screens on:\n\t4242.work\t(Detached)\n1 Socket in /run/screen/S-u.\n");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].session.name, "work");
        assert!(all[0].windows.is_empty());
    }

    #[test]
    fn no_server_is_an_empty_listing() {
        // tmux 3.5a before a server ever ran there, and after one exited.
        assert!(nothing_running("Error connecting to /tmp/tmux-1000/default (No such file or directory)\n"));
        assert!(nothing_running("no server running on /tmp/tmux-1000/default\n"));
        assert!(nothing_running("No Sockets found in /run/screen/S-u.\n"));
        assert!(!nothing_running("ssh: connect to host box port 22: Connection refused\n"));
    }

    /// What a remote shell does when tmux is missing, and when tmux finds no server.
    #[cfg(unix)]
    #[test]
    fn missing_multiplexer_and_no_server() {
        let sh = |script: &str| run(&CommandSpec::new("sh").args(["-c", script]), |_| {});
        let err = sh("echo 'bash: line 1: tmux: command not found' >&2; exit 127").unwrap_err();
        assert_eq!(err.downcast_ref::<NotInstalled>().unwrap().0, "bash: line 1: tmux: command not found");
        let err = sh("echo 'me@box: Permission denied (publickey).' >&2; exit 255").unwrap_err();
        assert!(err.downcast_ref::<NotInstalled>().is_none());
        assert!(err.to_string().starts_with("the host refused the login"));
        assert_eq!(sh("echo 'no server running on /tmp/tmux-0/default' >&2; exit 1").unwrap(), "");
    }

    #[test]
    fn a_snapshot_is_one_ssh_command() {
        let ssh = SshProfile { program: "ssh".into(), ..Default::default() };
        let spec = MuxTarget::Remote(Box::new(ssh)).batch(Tmux.list_all());
        let remote = spec.args.last().unwrap();
        assert!(remote.starts_with("tmux list-sessions -F 'S|:|#{session_id}"), "{remote}");
        assert!(remote.contains(" ';' list-windows -a -F 'W|:|"), "{remote}");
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
        let listed = client.snapshot().unwrap().into_iter().find(|l| l.session.name == name).unwrap();
        assert_eq!(listed.windows.len(), 1);
        client.kill(&name).unwrap();
        assert!(!client.sessions().unwrap().iter().any(|s| s.name == name));
        client.kill(&longer).unwrap();
    }
}
