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

/// Starts `cmd` so that its process ends with RedShell's even when RedShell
/// is killed or crashes and never gets to stop it (long-lived helpers such
/// as tunnels):
///
/// * Linux: the kernel sends it SIGTERM when the thread that started it
///   ends (`PR_SET_PDEATHSIG`), so start it from a thread that outlives it.
/// * Windows: it joins a job object that kills its processes once RedShell's
///   handle to it closes, which happens when RedShell exits however it does.
/// * macOS has no such mechanism: the process outlives a killed RedShell.
pub(crate) fn spawn_tied(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: the closure only makes async-signal-safe calls (prctl,
        // getppid) and builds errors that don't allocate.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                // RedShell may have died before the setting took effect.
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    let child = cmd.spawn()?;
    #[cfg(windows)]
    windows_job::adopt(&child);
    Ok(child)
}

#[cfg(windows)]
mod windows_job {
    use std::os::windows::io::AsRawHandle as _;
    use std::process::Child;
    use std::sync::OnceLock;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// RedShell's job: its handle is never closed, so the system closes it
    /// when RedShell exits and ends every process in it. `None` when it
    /// could not be made.
    fn job() -> Option<usize> {
        static JOB: OnceLock<Option<usize>> = OnceLock::new();
        *JOB.get_or_init(|| {
            // SAFETY: the handle is checked; the limit information is a plain
            // struct passed with its own size.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    log::warn!("tunnels may outlive RedShell: {}", std::io::Error::last_os_error());
                    return None;
                }
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
                if SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size)
                    == 0
                {
                    log::warn!("tunnels may outlive RedShell: {}", std::io::Error::last_os_error());
                    return None;
                }
                Some(job as usize)
            }
        })
    }

    /// Puts `child` in RedShell's job.
    pub(super) fn adopt(child: &Child) {
        let Some(job) = job() else { return };
        // SAFETY: both handles are open: the job's forever, the child's while `child` lives.
        let assigned = unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle()) };
        if assigned == 0 {
            log::warn!("a tunnel may outlive RedShell: {}", std::io::Error::last_os_error());
        }
    }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tied_process_ends_with_the_thread_that_started_it() {
        use std::os::unix::process::ExitStatusExt as _;
        let starter = std::thread::spawn(|| spawn_tied(Command::new("sleep").arg("30")).unwrap());
        let mut child = starter.join().unwrap();
        let status = wait_until(&mut child, Instant::now() + Duration::from_secs(5)).expect("it ended");
        assert_eq!(status.signal(), Some(libc::SIGTERM));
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
