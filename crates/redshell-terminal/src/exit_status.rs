//! Exit codes of PTY programs, reported the way a Unix shell reports them.

use portable_pty::ExitStatus;

/// The exit code of `status`, with a program killed by a signal reported as
/// 128 + the signal number (130 for Ctrl+C), like a shell's `$?`.
/// portable-pty reports such a program as code 1 plus the signal's
/// `strsignal` description, so the number is recovered from that text.
pub(crate) fn exit_code(status: &ExitStatus) -> i32 {
    match status.signal().and_then(signal_number) {
        Some(signo) => 128 + signo,
        None => status.exit_code() as i32,
    }
}

/// The signal number behind a `strsignal` description: `Interrupt: 2`
/// (macOS), `Signal 2` (no description) or a bare name such as
/// `Segmentation fault` (glibc, musl), which is looked up among this libc's
/// own descriptions. A number inside a name (`User defined signal 2`) is
/// part of the name, not the signal's.
fn signal_number(description: &str) -> Option<i32> {
    let numbered = description.rsplit_once(": ").map(|(_, n)| n).or_else(|| description.strip_prefix("Signal "));
    numbered.and_then(|n| n.parse().ok()).or_else(|| described_signal(description))
}

/// The signal this libc's `strsignal` describes as `description`.
#[cfg(unix)]
fn described_signal(description: &str) -> Option<i32> {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    // `strsignal` may reuse a static buffer, so its texts are copied once,
    // under the lock. 64 is SIGRTMAX on Linux; macOS stops at 31.
    static SIGNALS: OnceLock<HashMap<String, i32>> = OnceLock::new();
    let signals = SIGNALS.get_or_init(|| {
        let mut by_text = HashMap::new();
        let mut ambiguous = Vec::new();
        for signo in 1..=64 {
            let Some(text) = strsignal(signo) else { continue };
            if by_text.insert(text.clone(), signo).is_some() {
                ambiguous.push(text);
            }
        }
        // musl calls every unknown number "Unknown signal".
        for text in ambiguous {
            by_text.remove(&text);
        }
        by_text
    });
    signals.get(description).copied()
}

/// Windows programs are not ended by signals.
#[cfg(not(unix))]
fn described_signal(_description: &str) -> Option<i32> {
    None
}

/// A copy of `strsignal(signo)`, or `None` when it returns null.
#[cfg(unix)]
fn strsignal(signo: i32) -> Option<String> {
    // SAFETY: strsignal accepts any number and returns null or a
    // NUL-terminated string, which is copied before anything else runs.
    unsafe {
        let text = libc::strsignal(signo);
        (!text.is_null()).then(|| std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_signals_map_to_shell_codes() {
        for (description, code) in [("Interrupt: 2", 130), ("Signal 15", 143), ("User defined signal 2: 31", 159)] {
            assert_eq!(exit_code(&ExitStatus::with_signal(description)), code, "{description}");
        }
    }

    /// Whatever this libc calls a signal maps back to its number.
    #[cfg(unix)]
    #[test]
    fn described_signals_map_to_shell_codes() {
        for signo in [libc::SIGSEGV, libc::SIGABRT, libc::SIGPIPE, libc::SIGINT, libc::SIGTERM] {
            let text = strsignal(signo).unwrap();
            assert_eq!(exit_code(&ExitStatus::with_signal(&text)), 128 + signo, "{text}");
        }
    }

    #[test]
    fn plain_and_unknown_exits_keep_their_code() {
        assert_eq!(exit_code(&ExitStatus::with_exit_code(0)), 0);
        assert_eq!(exit_code(&ExitStatus::with_exit_code(2)), 2);
        assert_eq!(exit_code(&ExitStatus::with_signal("Not a signal")), 1);
    }
}
