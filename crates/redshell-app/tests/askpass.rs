//! End to end: `ssh-keygen` opens an encrypted key with the passphrase the
//! RedShell executable, run as its askpass helper, fetches from the broker.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use redshell_app::askpass::Broker;
use redshell_app::secrets::{MemoryStore, Secrets, passphrase_account};
use redshell_remote::askpass::OpenSshVersion;
use redshell_remote::{AskpassMode, AskpassTarget};

/// `ssh-keygen` (from `PATH`, or `REDSHELL_TEST_SSH_KEYGEN` to pick one
/// such as Windows' own OpenSSH), when the `ssh` beside it is 8.4 or later
/// (older clients ignore `SSH_ASKPASS_REQUIRE` and would prompt on the console).
fn modern_ssh_keygen() -> Result<PathBuf, String> {
    let keygen = match std::env::var_os("REDSHELL_TEST_SSH_KEYGEN").filter(|p| !p.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => which::which("ssh-keygen").map_err(|_| "ssh-keygen is not installed".to_owned())?,
    };
    let ssh = keygen.with_file_name(if cfg!(windows) { "ssh.exe" } else { "ssh" });
    let version = OpenSshVersion::detect(&ssh.display().to_string())
        .ok_or_else(|| format!("no OpenSSH ssh beside {}", keygen.display()))?;
    eprintln!("ssh-keygen: {} (OpenSSH {}.{})", keygen.display(), version.major, version.minor);
    if !version.honours_askpass_require() {
        return Err(format!("OpenSSH {}.{} ignores SSH_ASKPASS_REQUIRE", version.major, version.minor));
    }
    Ok(keygen)
}

#[test]
fn ssh_keygen_opens_an_encrypted_key_through_askpass() {
    let keygen = match modern_ssh_keygen() {
        Ok(keygen) => keygen,
        Err(why) => return eprintln!("skipped: {why}"),
    };
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Red Shell helper");
    std::fs::create_dir(&home).unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_redshell"));
    let helper = home.join(built.file_name().unwrap());
    std::fs::copy(built, &helper).unwrap();

    let key = home.join("id_ed25519");
    let passphrase = "correct horse battery staple";
    let generated = Command::new(&keygen)
        .args(["-q", "-t", "ed25519", "-C", "askpass-test", "-N", passphrase, "-f"])
        .arg(&key)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(generated.success(), "ssh-keygen could not create the key");

    let key_path = key.display().to_string();
    let secrets = Secrets::new(MemoryStore::default().with(&passphrase_account(&key_path), passphrase));
    let broker = Broker::start(Arc::new(secrets), helper).unwrap();
    // Older ssh-keygen asks "Enter passphrase:" without naming the key.
    let target = AskpassTarget { host: "test".into(), identity: Some(key_path), ..Default::default() };
    let env = broker.issue(target, AskpassMode::Background);
    assert!(env.values().all(|v| !v.contains(passphrase)));

    // stderr goes to a file: a helper that lingers would hold a pipe open.
    let log = home.join("stderr.txt");
    let mut child = Command::new(&keygen)
        .args(["-y", "-f"])
        .arg(&key)
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("ssh-keygen hung: {}", std::fs::read_to_string(&log).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let err = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(status.success(), "ssh-keygen failed ({status}): {err}");
    let out = out.join().unwrap().unwrap();
    assert!(out.starts_with("ssh-ed25519 "), "unexpected public key {out:?}");
}
