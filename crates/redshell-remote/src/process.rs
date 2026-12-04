//! One-shot helper processes (listings, uploads): no console window on
//! Windows, a deadline, and a one-line reason when they fail.

use std::io::Read;
use std::process::{Child, Command, ExitStatus};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::bail;
use redshell_core::CommandSpec;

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

/// Waits for `child` to exit, killing it at `deadline`.
pub(crate) fn wait_until(child: &mut Child, deadline: Instant) -> anyhow::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the host did not answer in time");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Reads `pipe` to its end on a thread of its own.
pub(crate) fn read_to_end(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut out);
        }
        out
    })
}

/// Whether ssh's `stderr` says the server refused the login
/// (`user@host: Permission denied (publickey,password).`).
pub(crate) fn login_denied(stderr: &str) -> bool {
    stderr.lines().any(|l| l.contains(": Permission denied (") && l.trim_end().ends_with(")."))
}

/// A short explanation of why a process failed, from its stderr, or
/// `fallback` when it said nothing.
pub(crate) fn failure_reason(stderr: &str, fallback: &str) -> String {
    if login_denied(stderr) {
        // Background runs never prompt: only keys, the agent and stored passwords sign in.
        "the host refused the login: background connections need a key, the agent or a saved password".into()
    } else if stderr.contains("Host key verification failed") {
        "the host key is not trusted yet; connect once from a tab to accept it".into()
    } else {
        stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or(fallback).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_process_past_its_deadline_is_killed() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        assert!(wait_until(&mut child, started + Duration::from_millis(100)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(child.try_wait().unwrap().is_some(), "the process is gone");
    }

    #[test]
    fn explains_failures() {
        assert!(
            failure_reason("user@box: Permission denied (publickey,password).\r\n", "failed")
                .starts_with("the host refused the login")
        );
        assert!(!login_denied("error connecting to /tmp/tmux-0/default (Permission denied)\n"));
        assert!(failure_reason("Host key verification failed.\n", "failed").starts_with("the host key is not trusted"));
        assert_eq!(
            failure_reason("ssh: connect to host box port 22: Connection refused\n\n", "failed"),
            "ssh: connect to host box port 22: Connection refused"
        );
        assert_eq!(failure_reason("", "the upload failed"), "the upload failed");
    }
}
