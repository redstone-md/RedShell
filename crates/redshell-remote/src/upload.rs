//! Copies pasted images to the machine a pane runs on (Paste Image), so a
//! program there can open them by path.
//!
//! The upload is a separate non-interactive `ssh` (or `wsl.exe`) process
//! with the image on stdin. The command it runs is fixed apart from the file
//! name, which is generated here.

use std::io::Write as _;
use std::process::Stdio;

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
    if let Some(mut stdin) = child.stdin.take() {
        // A failed connection closes the pipe early; its stderr says why.
        let _ = stdin.write_all(bytes);
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{}", failure_reason(&String::from_utf8_lossy(&out.stderr)));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let path = stdout.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    if !path.ends_with(&format!("/{name}")) || path.chars().any(char::is_control) {
        bail!("unexpected reply {path:?}");
    }
    Ok(path.to_owned())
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
    fn wsl_upload_skips_the_login_shell() {
        let spec = upload_command(&MuxTarget::Wsl { distribution: Some("Ubuntu".into()) }, "a.png");
        assert_eq!(spec.program, "wsl.exe");
        assert_eq!(spec.args, ["-d", "Ubuntu", "-e", "sh", "-c", SCRIPT, "sh", "a.png"]);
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
