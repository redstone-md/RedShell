//! Copies pasted images to the machine a pane runs on (Paste Image), so a
//! program there can open them by path.
//!
//! The upload is a separate non-interactive `ssh` process with the image
//! on stdin. The command it runs is fixed apart from the file
//! name, which is generated here.

use std::io::{Read, Write as _};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use redshell_core::CommandSpec;

use crate::mux::{MuxTarget, batch_command};

/// Run by `sh -c` on the far end with the file name as `$1`: stores stdin
/// in `~/.cache/redshell/paste` (private to the user), prints the file's
/// absolute path and deletes uploads older than a week.
const SCRIPT: &str = concat!(
    r#"umask 077; d="$HOME/.cache/redshell/paste"; mkdir -p "$d" || exit 1; "#,
    r#"cat > "$d/$1" || { rm -f "$d/$1"; exit 1; }; "#,
    r#"find "$d" -maxdepth 1 -type f -mtime +7 -delete 2>/dev/null; echo "$d/$1""#,
);

/// How long an upload may go without progress before its process is
/// killed. Each chunk ssh takes counts as progress, so a slow link that
/// keeps taking data never times out; connecting itself is bounded by ssh's
/// `ConnectTimeout`.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the upload process may take once it has every byte: ssh reads
/// ahead as far as its channel window (about 2 MiB) and still has to send
/// that, and the host has to store the file.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(60);

/// Bytes written to the upload process at a time, each one a sign of progress.
const CHUNK: usize = 64 * 1024;

/// Image formats the AI agents accept as attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageType {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageType {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }
}

/// An encoded image ready to upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImage {
    pub kind: ImageType,
    pub bytes: Vec<u8>,
}

/// A fresh, unique upload name such as `20261201-093012-1a2b3c4d.png`.
fn file_name(kind: ImageType) -> String {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{stamp}-{}.{}", &id[..8], kind.extension())
}

/// The process that stores an upload named `file_name` on `target`.
fn upload_command(target: &MuxTarget, file_name: &str) -> CommandSpec {
    target.batch(["sh", "-c", SCRIPT, "sh", file_name].map(String::from).into())
}

/// Uploads `image` to `target` and returns its absolute path there.
/// Blocking; call from a background thread.
pub fn upload_image(target: &MuxTarget, image: &PastedImage) -> anyhow::Result<String> {
    let name = file_name(image.kind);
    send(&upload_command(target, &name), &image.bytes, &name)
}

/// Runs `spec` with `bytes` on stdin and reads back the stored file's path.
fn send(spec: &CommandSpec, bytes: &[u8], name: &str) -> anyhow::Result<String> {
    let mut child = batch_command(spec)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("couldn't start `{}`", spec.program))?;
    // Writing blocks while a stalled connection takes no data, so it runs
    // beside the clock and counts what got through. A failed connection
    // closes the pipe early; its stderr says why.
    let written = Arc::new(AtomicU64::new(0));
    let (stdin, image, progress) = (child.stdin.take(), bytes.to_vec(), written.clone());
    std::thread::spawn(move || -> std::io::Result<()> {
        let Some(mut stdin) = stdin else { return Ok(()) };
        for chunk in image.chunks(CHUNK) {
            stdin.write_all(chunk)?;
            progress.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
        Ok(())
    });
    let (stdout, stderr) = (read_to_end(child.stdout.take()), read_to_end(child.stderr.take()));
    let watchdog = Watchdog::new(bytes.len() as u64, IDLE_TIMEOUT, DRAIN_TIMEOUT, Instant::now());
    let status = wait_while_progressing(&mut child, &written, watchdog)?;
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        bail!("{}", failure_reason(&String::from_utf8_lossy(&stderr)));
    }
    let stdout = String::from_utf8_lossy(&stdout);
    let path = stdout.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    if !path.ends_with(&format!("/{name}")) || path.chars().any(char::is_control) {
        bail!("unexpected reply {path:?}");
    }
    Ok(path.to_owned())
}

/// Waits for `child` to exit, killing it once `watchdog` finds that the
/// `written` byte count has stopped growing.
fn wait_while_progressing(
    child: &mut Child,
    written: &AtomicU64,
    mut watchdog: Watchdog,
) -> anyhow::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if watchdog.expired(written.load(Ordering::Relaxed), Instant::now()) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the host stopped answering");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Tells when a transfer of `total` bytes has stalled: its clock starts at
/// spawn and restarts whenever more bytes have been written. It runs out
/// after `idle` while bytes are left to write and after `drain` once all
/// of them are.
#[derive(Debug)]
struct Watchdog {
    total: u64,
    idle: Duration,
    drain: Duration,
    written: u64,
    last_progress: Instant,
}

impl Watchdog {
    fn new(total: u64, idle: Duration, drain: Duration, now: Instant) -> Self {
        Self { total, idle, drain, written: 0, last_progress: now }
    }

    /// Records that `written` bytes were sent by `now`; `true` once the
    /// limit has passed without a new one.
    fn expired(&mut self, written: u64, now: Instant) -> bool {
        if written > self.written {
            self.written = written;
            self.last_progress = now;
        }
        let limit = if self.written >= self.total { self.drain } else { self.idle };
        now.duration_since(self.last_progress) >= limit
    }
}

/// Reads `pipe` to its end on a thread of its own.
fn read_to_end(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut out);
        }
        out
    })
}

/// A short explanation of why the upload process failed, from its stderr.
fn failure_reason(stderr: &str) -> String {
    if stderr.contains("Permission denied") {
        // BatchMode turns password and passphrase prompts into this.
        "key or agent authentication is required".into()
    } else if stderr.contains("Host key verification failed") {
        "the host key is not trusted yet; connect once from a tab to accept it".into()
    } else {
        stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("the upload failed").to_owned()
    }
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::SshHost;

    use super::*;
    use crate::ssh::SshProfile;

    #[cfg(unix)]
    #[test]
    fn a_process_without_progress_is_killed() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        let watchdog = Watchdog::new(1, Duration::from_millis(100), Duration::from_millis(100), started);
        assert!(wait_while_progressing(&mut child, &AtomicU64::new(0), watchdog).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(child.try_wait().unwrap().is_some(), "the process is gone");
    }

    /// A watchdog for a 4-byte upload with the real limits, and a clock.
    fn watchdog() -> (Watchdog, impl Fn(u64) -> Instant) {
        let start = Instant::now();
        (Watchdog::new(4, IDLE_TIMEOUT, DRAIN_TIMEOUT, start), move |secs| start + Duration::from_secs(secs))
    }

    #[test]
    fn progress_keeps_a_slow_transfer_alive() {
        let (mut watchdog, at) = watchdog();
        assert!(!watchdog.expired(0, at(29)));
        // A byte every 20 s keeps it going far past one limit.
        for (written, secs) in [(1, 20), (2, 40), (3, 60)] {
            assert!(!watchdog.expired(written, at(secs)), "{secs} s");
        }
        assert!(watchdog.expired(3, at(90)), "30 s without a byte");
    }

    #[test]
    fn a_fully_written_transfer_gets_longer_to_finish() {
        let (mut watchdog, at) = watchdog();
        assert!(!watchdog.expired(4, at(10)));
        assert!(!watchdog.expired(4, at(69)));
        assert!(watchdog.expired(4, at(70)));
    }

    #[test]
    fn a_transfer_that_never_starts_expires() {
        let (mut watchdog, at) = watchdog();
        assert!(watchdog.expired(0, at(30)));
    }

    #[test]
    fn ssh_upload_runs_a_fixed_script_in_batch_mode() {
        let host =
            SshHost { name: "box".into(), host: "box.example.com".into(), port: Some(2222), ..Default::default() };
        let ssh = SshProfile { host, program: "ssh".into(), keep_alive_secs: 0, from_config: false };
        let spec = upload_command(&MuxTarget::Remote(Box::new(ssh)), "20261201-093012-1a2b3c4d.png");
        assert_eq!(spec.program, "ssh");
        let (remote, options) = spec.args.split_last().unwrap();
        assert_eq!(
            options,
            ["-p", "2222", "-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "box.example.com"].map(String::from)
        );
        assert_eq!(*remote, format!("sh -c '{SCRIPT}' sh 20261201-093012-1a2b3c4d.png"));
        assert!(!SCRIPT.contains('\''), "the script must survive single quoting");
    }

    #[test]
    fn file_names_are_unique_and_plain() {
        let (a, b) = (file_name(ImageType::Png), file_name(ImageType::Jpeg));
        assert_ne!(a, b);
        assert!(a.ends_with(".png") && b.ends_with(".jpg"));
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'), "{a}");
    }

    #[test]
    fn explains_failures() {
        assert_eq!(
            failure_reason("user@box: Permission denied (publickey,password).\r\n"),
            "key or agent authentication is required"
        );
        assert!(failure_reason("Host key verification failed.\n").starts_with("the host key is not trusted"));
        assert_eq!(
            failure_reason("ssh: connect to host box port 22: Connection refused\n\n"),
            "ssh: connect to host box port 22: Connection refused"
        );
        assert_eq!(failure_reason(""), "the upload failed");
    }

    /// Runs the script itself with a private `$HOME`.
    #[cfg(unix)]
    #[test]
    fn script_stores_the_image_privately_and_prunes_old_uploads() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::{Duration, SystemTime};

        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".cache/redshell/paste");
        std::fs::create_dir_all(&dir).unwrap();
        let age = |days: u64| SystemTime::now() - Duration::from_secs(days * 86_400);
        for (name, days) in [("old.png", 8), ("recent.png", 2)] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            file.set_modified(age(days)).unwrap();
        }

        let spec = upload_command(&MuxTarget::Local, "new.png").env("HOME", home.path().display().to_string());
        let path = send(&spec, b"\x89PNG bytes", "new.png").unwrap();

        assert_eq!(path, dir.join("new.png").display().to_string());
        assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG bytes");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!dir.join("old.png").exists());
        assert!(dir.join("recent.png").exists());
    }
}
