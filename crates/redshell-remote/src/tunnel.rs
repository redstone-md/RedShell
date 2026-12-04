//! Port forwards as background tunnels: one `ssh -N` process per forward
//! (see [`SshProfile::tunnel`]), watched on a thread of its own.
//!
//! A tunnel is [`TunnelState::Starting`] until its process has lived through
//! a short grace period and, for a local or SOCKS forward, its port accepts
//! a connection: only then is ssh logged in and listening. Logging in may
//! wait on a password dialog for minutes, so only the process ending makes
//! a tunnel fail, with the reason ssh gave. Nothing is ever restarted: a
//! failed or stopped tunnel stays so until it is started again.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use redshell_core::CommandSpec;
use redshell_core::settings::{ForwardKind, PortForward};

use crate::askpass::CHANNEL_ENV;
use crate::process::{batch_command, failure_reason, login_denied, spawn_tied};
use crate::ssh::SshProfile;

/// What a tunnel is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelState {
    /// ssh is connecting, logging in or setting up the forward.
    Starting,
    Up,
    /// ssh ended on its own; why, in its words.
    Failed(String),
    /// Stopped by the user (or never started).
    Stopped,
}

impl TunnelState {
    /// Running or about to: stopping it is what toggling does.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Starting | Self::Up)
    }

    /// One word or a short phrase for menus and pickers.
    pub fn label(&self) -> &str {
        match self {
            Self::Starting => "Starting…",
            Self::Up => "Up",
            Self::Failed(_) => "Failed",
            Self::Stopped => "Stopped",
        }
    }
}

/// How a tunnel is watched; shorter in tests.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long ssh must live before it can count as up: a forward that
    /// can't be set up ends it right after login (`ExitOnForwardFailure`).
    pub grace: Duration,
    /// How often the process and the port are looked at.
    pub poll: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { grace: Duration::from_millis(1500), poll: Duration::from_millis(250) }
    }
}

/// One running forward. Dropping it stops the process.
pub struct Tunnel {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<TunnelState>,
    child: Mutex<Option<Child>>,
    stopping: AtomicBool,
}

impl Tunnel {
    /// Starts `forward` through `ssh` and watches it off the calling
    /// thread; `changed` hears each new state (from that thread).
    pub fn start(
        ssh: SshProfile,
        forward: &PortForward,
        timing: Timing,
        changed: impl Fn(&TunnelState) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(TunnelState::Starting),
            child: Mutex::new(None),
            stopping: AtomicBool::new(false),
        });
        let watch = Watch { shared: shared.clone(), probe: probe_address(forward), timing, changed: Box::new(changed) };
        let spec = ssh.tunnel(forward);
        let spawned = std::thread::Builder::new().name("redshell-tunnel".into()).spawn(move || watch.run(&ssh, &spec));
        if let Err(err) = spawned {
            *shared.state.lock() = TunnelState::Failed(format!("couldn't watch the tunnel: {err}"));
        }
        Self { shared }
    }

    pub fn state(&self) -> TunnelState {
        self.shared.state.lock().clone()
    }

    /// Ends the process now; the tunnel then reports [`TunnelState::Stopped`].
    pub fn stop(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        if let Some(child) = self.shared.child.lock().as_mut() {
            let _ = child.kill();
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The watching thread's side of a tunnel.
struct Watch {
    shared: Arc<Shared>,
    /// Where a local or SOCKS forward listens once it is up.
    probe: Option<(String, u16)>,
    timing: Timing,
    changed: Box<dyn Fn(&TunnelState) + Send>,
}

impl Watch {
    fn run(self, ssh: &SshProfile, spec: &CommandSpec) {
        // Tied to this thread, which lives as long as the process does.
        let spawned = spawn_tied(batch_command(spec).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()));
        let mut child = match spawned {
            Ok(child) => child,
            Err(err) => return self.set(TunnelState::Failed(format!("couldn't start `{}`: {err}", spec.program))),
        };
        let stderr = read_tail(child.stderr.take());
        *self.shared.child.lock() = Some(child);
        // A stop that came before the process existed.
        if self.shared.stopping.load(Ordering::SeqCst) {
            self.kill();
        }
        let started = Instant::now();
        let mut up = false;
        let status = loop {
            if let Some(status) = self.exited() {
                break status;
            }
            if !up && started.elapsed() >= self.timing.grace && self.listening() && self.exited().is_none() {
                up = true;
                self.set(TunnelState::Up);
            }
            std::thread::sleep(self.timing.poll);
        };
        // A process ssh started (ProxyCommand) may hold stderr open: wait a little only.
        let stderr = wait_briefly(stderr);
        let denied = login_denied(&stderr);
        ssh.finished(spec, denied);
        if self.shared.stopping.load(Ordering::SeqCst) {
            self.set(TunnelState::Stopped);
        } else {
            let asked = spec.env.contains_key(CHANNEL_ENV);
            self.set(TunnelState::Failed(reason(&stderr, status, Ending { denied, asked, up })));
        }
    }

    /// How the process ended, once it has.
    fn exited(&self) -> Option<ExitStatus> {
        let mut child = self.shared.child.lock();
        let status = child.as_mut()?.try_wait().ok()??;
        child.take();
        Some(status)
    }

    fn kill(&self) {
        if let Some(child) = self.shared.child.lock().as_mut() {
            let _ = child.kill();
        }
    }

    /// Whether the forward's port takes connections; always for a remote
    /// forward, whose port is on the host.
    fn listening(&self) -> bool {
        let Some((host, port)) = &self.probe else { return true };
        let addresses = (host.as_str(), *port).to_socket_addrs().into_iter().flatten();
        addresses.into_iter().any(|a| TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok())
    }

    fn set(&self, state: TunnelState) {
        *self.shared.state.lock() = state.clone();
        (self.changed)(&state);
    }
}

/// Where to look for a local or SOCKS forward's listener: its bind address,
/// or loopback for ssh's default and the wildcard addresses.
fn probe_address(forward: &PortForward) -> Option<(String, u16)> {
    if forward.kind == ForwardKind::Remote {
        return None;
    }
    let host = match forward.bind_address.as_deref() {
        None | Some("" | "*" | "0.0.0.0" | "localhost") => "127.0.0.1",
        Some("::") => "::1",
        Some(address) => address,
    };
    Some((host.to_owned(), forward.bind_port))
}

/// Lines of stderr kept: a tunnel can run for days, and only how it ended matters.
const STDERR_LINES: usize = 20;

/// Reads `pipe` to its end on a thread of its own, keeping its last lines.
fn read_tail(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut tail = VecDeque::new();
        for line in pipe.into_iter().flat_map(|p| BufReader::new(p).lines()).map_while(Result::ok) {
            if tail.len() == STDERR_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        Vec::from(tail).join("\n")
    })
}

/// What the reader of the process's stderr got, waiting at most a second.
fn wait_briefly(reader: std::thread::JoinHandle<String>) -> String {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if reader.is_finished() { reader.join().unwrap_or_default() } else { String::new() }
}

/// How a tunnel's ssh ended, besides what it said.
#[derive(Clone, Copy)]
struct Ending {
    /// The server refused the login.
    denied: bool,
    /// RedShell could ask for passwords (askpass).
    asked: bool,
    /// The tunnel had come up.
    up: bool,
}

/// Why a tunnel's ssh ended, from its `stderr`: the login refused, or what
/// it said last; while starting, also what it said first (`bind …: Address
/// already in use` before `Could not request local forwarding.`).
fn reason(stderr: &str, status: ExitStatus, ending: Ending) -> String {
    let Ending { denied, asked, up } = ending;
    if denied {
        return if asked {
            "the host refused the login".into()
        } else {
            "the host refused the login; a tunnel signs in with a key, the agent or a saved password unless \
             RedShell can ask (ssh.askpass, OpenSSH 8.4 or newer)"
                .into()
        };
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
        .collect();
    match lines.as_slice() {
        [] => failure_reason("", &format!("ssh ended ({status})")),
        [first, .., last] if !up && !stderr.contains("Host key verification failed") => format!("{first} {last}"),
        _ => failure_reason(&lines.join("\n"), ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_socks_forwards_are_probed_on_loopback() {
        let forward = |kind, bind: Option<&str>| PortForward {
            kind,
            bind_address: bind.map(Into::into),
            bind_port: 8080,
            ..Default::default()
        };
        let probe = |kind, bind| probe_address(&forward(kind, bind)).map(|(host, _)| host);
        assert_eq!(probe(ForwardKind::Local, None).as_deref(), Some("127.0.0.1"));
        assert_eq!(probe(ForwardKind::Dynamic, Some("*")).as_deref(), Some("127.0.0.1"));
        assert_eq!(probe(ForwardKind::Local, Some("::")).as_deref(), Some("::1"));
        assert_eq!(probe(ForwardKind::Local, Some("10.0.0.2")).as_deref(), Some("10.0.0.2"));
        assert_eq!(probe(ForwardKind::Remote, None), None);
    }

    #[cfg(unix)]
    #[test]
    fn reasons_keep_what_ssh_said_first_and_last() {
        use std::os::unix::process::ExitStatusExt as _;
        let status = ExitStatus::from_raw(255 << 8);
        let bind = "bind [127.0.0.1]:8080: Address already in use\n\
                    channel_setup_fwd_listener_tcpip: cannot listen to port: 8080\n\
                    Could not request local forwarding.\n";
        let starting = Ending { denied: false, asked: true, up: false };
        assert_eq!(
            reason(bind, status, starting),
            "bind [127.0.0.1]:8080: Address already in use Could not request local forwarding."
        );
        let refused = "Warning: Permanently added 'b' to the list of known hosts.\n\
                       ssh: connect to host b port 22: Connection refused\n";
        assert_eq!(reason(refused, status, starting), "ssh: connect to host b port 22: Connection refused");
        let denied = Ending { denied: true, ..starting };
        assert_eq!(reason("me@b: Permission denied (publickey).\n", status, denied), "the host refused the login");
        assert!(reason("Host key verification failed.\n", status, starting).starts_with("the host key"));
        assert!(reason("", status, starting).starts_with("ssh ended"));
        // Once up, what it said days ago is no reason.
        let old = "channel 2: open failed: connect failed: Connection refused\nTimeout, server b not responding.\n";
        let up = Ending { up: true, ..starting };
        assert_eq!(reason(old, status, up), "Timeout, server b not responding.");
    }

    #[test]
    fn only_the_last_lines_of_stderr_are_kept() {
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let tail = wait_briefly(read_tail(Some(std::io::Cursor::new(text))));
        assert_eq!(tail.lines().count(), STDERR_LINES);
        assert_eq!(tail.lines().last(), Some("line 99"));
    }

    /// A fake `ssh` that runs `script` with sh, after answering `-V`.
    #[cfg(unix)]
    mod fake {
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::Path;
        use std::sync::mpsc::{Receiver, channel};

        use redshell_core::settings::SshHost;

        use super::*;

        /// A host whose "ssh" runs `script` (from `dir`) with sh. The one
        /// fake ssh, shared by every test and every run, runs the script its
        /// destination names: an executable written while another test forks
        /// can't be run until that child has exec'd ("Text file busy"). It
        /// lives at a fixed path in the temp folder, so runs leave no new
        /// folders behind, and is replaced by a rename, never rewritten.
        pub fn ssh(dir: &Path, script: &str) -> SshProfile {
            static PROGRAM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let program = PROGRAM.get_or_init(|| {
                const DISPATCH: &str =
                    "#!/bin/sh\n[ \"$1\" = -V ] && exit 0\nfor last; do :; done\nexec sh \"$last\"\n";
                let folder = std::env::temp_dir().join("redshell-test-fake-ssh");
                std::fs::create_dir_all(&folder).unwrap();
                let path = folder.join("ssh");
                if std::fs::read_to_string(&path).ok().as_deref() != Some(DISPATCH) {
                    let staged = folder.join(format!("ssh.{}", std::process::id()));
                    std::fs::write(&staged, DISPATCH).unwrap();
                    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
                    std::fs::rename(&staged, &path).unwrap();
                }
                let runnable = || std::process::Command::new(&path).arg("-V").status().is_ok();
                while !runnable() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                path.display().to_string()
            });
            let path = dir.join("script.sh");
            std::fs::write(&path, script).unwrap();
            let host = SshHost { name: "box".into(), host: path.display().to_string(), ..Default::default() };
            SshProfile { host, program: program.clone(), ..Default::default() }
        }

        pub const FAST: Timing = Timing { grace: Duration::from_millis(200), poll: Duration::from_millis(20) };

        /// A tunnel and the states it reports.
        pub fn start(ssh: SshProfile, forward: &PortForward) -> (Tunnel, Receiver<TunnelState>) {
            let (tx, rx) = channel();
            let tunnel = Tunnel::start(ssh, forward, FAST, move |state| _ = tx.send(state.clone()));
            (tunnel, rx)
        }

        pub fn next(rx: &Receiver<TunnelState>) -> TunnelState {
            rx.recv_timeout(Duration::from_secs(10)).expect("a state change")
        }

        /// A port nothing listens on.
        pub fn free_port() -> u16 {
            std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_local_forward_is_up_once_its_port_listens() {
        let dir = tempfile::tempdir().unwrap();
        let port = fake::free_port();
        // Listens on the port a second after starting, as ssh does once logged in.
        let listen = format!(
            "sleep 1; exec python3 -c 'import socket,time; s=socket.socket(); s.bind((\"127.0.0.1\", {port})); \
             s.listen(); time.sleep(30)'"
        );
        let forward =
            PortForward { bind_port: port, target_host: Some("db".into()), target_port: Some(1), ..Default::default() };
        let started = Instant::now();
        let (tunnel, rx) = fake::start(fake::ssh(dir.path(), &listen), &forward);
        assert_eq!(tunnel.state(), TunnelState::Starting);
        assert_eq!(fake::next(&rx), TunnelState::Up);
        assert!(started.elapsed() >= Duration::from_secs(1), "not before the port listens");
        tunnel.stop();
        assert_eq!(fake::next(&rx), TunnelState::Stopped);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the process is gone");
    }

    #[cfg(unix)]
    #[test]
    fn a_forward_ssh_gives_up_on_fails_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let script = "echo 'bind [127.0.0.1]:80: Permission denied' >&2; echo 'Could not request local forwarding.' >&2; exit 255";
        let forward = PortForward { bind_port: 80, ..Default::default() };
        let (tunnel, rx) = fake::start(fake::ssh(dir.path(), script), &forward);
        let failed =
            TunnelState::Failed("bind [127.0.0.1]:80: Permission denied Could not request local forwarding.".into());
        assert_eq!(fake::next(&rx), failed);
        assert_eq!(tunnel.state(), failed);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "never restarted");
    }

    #[cfg(unix)]
    #[test]
    fn a_remote_forward_is_up_after_the_grace_period_and_fails_when_ssh_dies() {
        let dir = tempfile::tempdir().unwrap();
        let script = "sleep 1; echo 'Connection to box closed by remote host.' >&2; exit 255";
        let forward = PortForward { kind: ForwardKind::Remote, bind_port: 9000, ..Default::default() };
        let (_tunnel, rx) = fake::start(fake::ssh(dir.path(), script), &forward);
        assert_eq!(fake::next(&rx), TunnelState::Up);
        assert_eq!(fake::next(&rx), TunnelState::Failed("Connection to box closed by remote host.".into()));
    }

    #[cfg(unix)]
    #[test]
    fn a_tunnel_waiting_to_log_in_stays_starting_until_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let forward = PortForward { kind: ForwardKind::Dynamic, bind_port: fake::free_port(), ..Default::default() };
        let (tunnel, rx) = fake::start(fake::ssh(dir.path(), "exec sleep 30"), &forward);
        assert!(rx.recv_timeout(fake::FAST.grace * 3).is_err(), "no port, no Up");
        drop(tunnel);
        assert_eq!(fake::next(&rx), TunnelState::Stopped);
    }
}
