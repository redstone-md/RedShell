//! Copies pasted images to the machine a pane runs on (Paste Image), so a
//! program there can open them by path.
//!
//! The upload is a separate non-interactive `ssh` process with the image
//! on stdin. The command it runs is fixed apart from the file
//! name, which is generated here.

use std::io::{Read, Write as _};
use std::process::{Child, ExitStatus, Stdio};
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

/// How long an upload may take in all (connecting, sending and storing)
/// before its process is killed.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);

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
    // beside the clock. A failed connection closes the pipe early; its
    // stderr says why.
    let (stdin, bytes) = (child.stdin.take(), bytes.to_vec());
    std::thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(&bytes)));
    let (stdout, stderr) = (read_to_end(child.stdout.take()), read_to_end(child.stderr.take()));
    let status = wait_until(&mut child, Instant::now() + UPLOAD_TIMEOUT)?;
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

/// Waits for `child` to exit, killing it at `deadline`.
fn wait_until(child: &mut Child, deadline: Instant) -> anyhow::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the host did not answer in time");
        }
        std::thread::sleep(Duration::from_millis(50));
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
    fn a_process_past_its_deadline_is_killed() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        assert!(wait_until(&mut child, started + Duration::from_millis(100)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(child.try_wait().unwrap().is_some(), "the process is gone");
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
