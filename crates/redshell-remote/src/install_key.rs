//! Installs a public key on an SSH host, as `ssh-copy-id` does (Windows has
//! none): picks the key ([`choose_key`]), makes one when there is none
//! ([`generate_key`]) and appends it to the host's
//! `~/.ssh/authorized_keys` ([`install_key`]).
//!
//! Installing runs a separate `ssh` process whose prompts go to RedShell's
//! dialogs (askpass, interactive), so the password it takes to get in is
//! asked for like a tab's. The command it runs is fixed apart from the
//! key, which is passed as an argument.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use redshell_core::CommandSpec;

use crate::askpass::{AskpassMode, CHANNEL_ENV};
use crate::mux::shell_join;
use crate::process::{batch_command, failure_reason, login_denied, read_to_end, wait_until};
use crate::ssh::SshProfile;

/// Run by `sh -c` on the host with the public key as `$1`: appends it to
/// `~/.ssh/authorized_keys` unless that already has the line, starting a
/// line of its own when the file does not end with one, and creates what is
/// missing private to the user (`umask 077`). SELinux contexts are restored
/// where that applies, as `ssh-copy-id` does.
const SCRIPT: &str = concat!(
    r#"umask 077; cd || exit 1; mkdir -p .ssh || exit 1; f=.ssh/authorized_keys; "#,
    r#"if [ -f "$f" ] && grep -qxF "$1" "$f"; then exit 0; fi; "#,
    r#"if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then echo >> "$f" || exit 1; fi; "#,
    r#"printf "%s\n" "$1" >> "$f" || exit 1; "#,
    r#"if type restorecon >/dev/null 2>&1; then restorecon -F .ssh "$f"; fi"#,
);

/// The keys ssh tries by itself, in the order a host without a key file
/// gets one of them installed.
const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

/// How long installing may take in all: the user may take a while to type
/// a password (the broker gives up on a question after five minutes).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(6 * 60);

/// The key to install on a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyChoice {
    /// A key pair that exists: the private key (its public half is next to
    /// it, see [`public_key_path`]).
    Existing(PathBuf),
    /// There is no key yet: a new ed25519 key would go here.
    Generate(PathBuf),
}

/// The key for a host: its key file when it has one, otherwise the first
/// default key in `ssh_dir` that has its `.pub`, otherwise a new
/// `id_ed25519` there. A private key without its `.pub` is never replaced.
pub fn choose_key(identity: Option<&Path>, ssh_dir: &Path) -> anyhow::Result<KeyChoice> {
    if let Some(identity) = identity {
        return Ok(KeyChoice::Existing(identity.to_owned()));
    }
    if let Some(found) = DEFAULT_KEYS.iter().map(|k| ssh_dir.join(k)).find(|k| public_key_path(k).is_file()) {
        return Ok(KeyChoice::Existing(found));
    }
    let new = ssh_dir.join(DEFAULT_KEYS[0]);
    if new.exists() {
        bail!("{} has no public key next to it", new.display());
    }
    Ok(KeyChoice::Generate(new))
}

/// Where the public half of `private` is: the same path plus `.pub`.
pub fn public_key_path(private: &Path) -> PathBuf {
    let mut path = private.as_os_str().to_owned();
    path.push(".pub");
    PathBuf::from(path)
}

/// The public key of `private`, as the one line `authorized_keys` takes.
pub fn read_public_key(private: &Path) -> anyhow::Result<String> {
    let path = public_key_path(private);
    let text = std::fs::read_to_string(&path).with_context(|| format!("couldn't read {}", path.display()))?;
    public_key_line(&text).with_context(|| format!("{} doesn't hold one public key", path.display()))
}

/// `text` as one `authorized_keys` line: a single line of printable text
/// that starts with a key type.
fn public_key_line(text: &str) -> Option<String> {
    let line = text.trim();
    let typed = ["ssh-", "ecdsa-", "sk-"].iter().any(|t| line.starts_with(t)) && line.contains(' ');
    (typed && !line.chars().any(char::is_control)).then(|| line.to_owned())
}

/// Makes a new ed25519 key without a passphrase at `private` with
/// `ssh-keygen`. Refuses when either half exists. Blocking.
pub fn generate_key(private: &Path) -> anyhow::Result<()> {
    if private.exists() || public_key_path(private).exists() {
        bail!("{} already exists", private.display());
    }
    if let Some(dir) = private.parent().filter(|d| !d.exists()) {
        create_private_dir(dir)?;
    }
    let path = private.display().to_string();
    let spec = CommandSpec::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f", &path].map(String::from));
    let out = batch_command(&spec).stdin(Stdio::null()).output().context("couldn't start ssh-keygen")?;
    if !out.status.success() {
        bail!("{}", failure_reason(&String::from_utf8_lossy(&out.stderr), "ssh-keygen failed"));
    }
    Ok(())
}

fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).with_context(|| format!("couldn't create {}", dir.display()))
}

/// The process that adds `key` to `ssh`'s `authorized_keys`.
fn install_command(ssh: &SshProfile, key: &str) -> CommandSpec {
    let argv = ["sh", "-c", SCRIPT, "sh", key].map(String::from);
    ssh.piped(shell_join(&argv), AskpassMode::Interactive { pane: None })
}

/// Adds the public key `key` (see [`read_public_key`]) to the host's
/// `~/.ssh/authorized_keys`; nothing changes when it is there already.
/// Blocking: it waits for the user to answer ssh's prompts.
pub fn install_key(ssh: &SshProfile, key: &str) -> anyhow::Result<()> {
    let spec = install_command(ssh, key);
    let mut child = batch_command(&spec)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("couldn't start `{}`", spec.program))?;
    let stderr = read_to_end(child.stderr.take());
    let status = wait_until(&mut child, Instant::now() + INSTALL_TIMEOUT)?;
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    let denied = login_denied(&stderr);
    ssh.finished(&spec, denied);
    match (status.success(), denied, spec.env.contains_key(CHANNEL_ENV)) {
        (true, ..) => Ok(()),
        (false, true, true) => bail!("the host refused the login"),
        (false, true, false) => bail!(
            "the host refused the login, and RedShell can't ask for a password here: that needs ssh.askpass on \
             and OpenSSH 8.4 or newer"
        ),
        (false, false, _) => bail!("{}", failure_reason(&stderr, "installing the key failed")),
    }
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::SshHost;

    use super::*;

    #[test]
    fn the_key_is_passed_to_a_fixed_script() {
        let host = SshHost { name: "box".into(), host: "box.example.com".into(), ..Default::default() };
        let ssh = SshProfile { host, program: "ssh".into(), ..Default::default() };
        let key = "ssh-ed25519 AAAAC3Nza me@laptop's key";
        let spec = install_command(&ssh, key);
        let (remote, options) = spec.args.split_last().unwrap();
        assert_eq!(options, ["-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "box.example.com"].map(String::from));
        assert_eq!(*remote, format!(r#"sh -c '{SCRIPT}' sh 'ssh-ed25519 AAAAC3Nza me@laptop'\''s key'"#));
        assert!(!SCRIPT.contains('\''), "the script must survive single quoting");
    }

    #[test]
    fn a_host_without_a_key_file_gets_the_first_default_key() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path();
        let identity = Path::new("/keys/work");
        assert_eq!(choose_key(Some(identity), ssh).unwrap(), KeyChoice::Existing(identity.into()));
        assert_eq!(choose_key(None, ssh).unwrap(), KeyChoice::Generate(ssh.join("id_ed25519")));
        std::fs::write(ssh.join("id_rsa.pub"), "ssh-rsa AAAA me").unwrap();
        std::fs::write(ssh.join("id_ecdsa"), "private, no .pub").unwrap();
        assert_eq!(choose_key(None, ssh).unwrap(), KeyChoice::Existing(ssh.join("id_rsa")));
        std::fs::write(ssh.join("id_ecdsa.pub"), "ecdsa-sha2-nistp256 AAAA me").unwrap();
        assert_eq!(choose_key(None, ssh).unwrap(), KeyChoice::Existing(ssh.join("id_ecdsa")));
    }

    #[test]
    fn an_existing_private_key_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("id_ed25519"), "private").unwrap();
        assert!(choose_key(None, dir.path()).is_err());
        assert!(generate_key(&dir.path().join("id_ed25519")).is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("id_ed25519")).unwrap(), "private");
    }

    #[test]
    fn public_keys_are_one_line() {
        assert_eq!(public_key_line("ssh-ed25519 AAAA me@box\n").as_deref(), Some("ssh-ed25519 AAAA me@box"));
        assert!(public_key_line("sk-ssh-ed25519@openssh.com AAAA").is_some());
        assert!(public_key_line("ssh-ed25519 AAAA a\nssh-rsa BBBB b").is_none());
        assert!(public_key_line("-----BEGIN OPENSSH PRIVATE KEY-----").is_none());
        assert!(public_key_line("").is_none());
    }

    /// Runs the script itself with a private `$HOME`.
    #[cfg(unix)]
    #[test]
    fn script_appends_the_key_once_on_a_line_of_its_own() {
        use std::os::unix::fs::PermissionsExt as _;

        let run = |home: &Path, key: &str| {
            let status =
                std::process::Command::new("sh").args(["-c", SCRIPT, "sh", key]).env("HOME", home).status().unwrap();
            assert!(status.success());
        };
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".ssh/authorized_keys");
        run(home.path(), "ssh-ed25519 AAAA first");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ssh-ed25519 AAAA first\n");
        assert_eq!(std::fs::metadata(home.path().join(".ssh")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        std::fs::write(&file, "ssh-rsa BBBB no newline").unwrap();
        run(home.path(), "ssh-ed25519 AAAA first");
        run(home.path(), "ssh-ed25519 AAAA first");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ssh-rsa BBBB no newline\nssh-ed25519 AAAA first\n");
    }
}
