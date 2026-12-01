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

/// The signal number behind a `strsignal` description: `Interrupt` (glibc,
/// musl), `Interrupt: 2` (macOS) or `Signal 2` (no description). Only the
/// signals that end programs in a terminal are named; a number elsewhere
/// (`User defined signal 2`) is part of the name, not the signal's.
fn signal_number(description: &str) -> Option<i32> {
    let numbered = description.rsplit_once(": ").map(|(_, n)| n).or_else(|| description.strip_prefix("Signal "));
    numbered.and_then(|n| n.parse().ok()).or(match description {
        "Hangup" => Some(1),
        "Interrupt" => Some(2),
        "Quit" => Some(3),
        "Killed" => Some(9),
        "Terminated" => Some(15),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_map_to_shell_codes() {
        for (description, code) in
            [("Interrupt", 130), ("Terminated", 143), ("Hangup", 129), ("Interrupt: 2", 130), ("Signal 15", 143)]
        {
            assert_eq!(exit_code(&ExitStatus::with_signal(description)), code, "{description}");
        }
    }

    #[test]
    fn plain_and_unknown_exits_keep_their_code() {
        assert_eq!(exit_code(&ExitStatus::with_exit_code(0)), 0);
        assert_eq!(exit_code(&ExitStatus::with_exit_code(2)), 2);
        assert_eq!(exit_code(&ExitStatus::with_signal("Segmentation fault")), 1);
        assert_eq!(exit_code(&ExitStatus::with_signal("User defined signal 2")), 1);
        assert_eq!(exit_code(&ExitStatus::with_signal("User defined signal 2: 31")), 159);
    }
}
