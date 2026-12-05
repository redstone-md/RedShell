//! Writes a panic to `data/crash.log` before the app goes down. Release
//! builds abort on panic, and on Windows they have no console, so without
//! this a panic on any thread closes every window and leaves no trace.

use std::io::Write as _;
use std::path::PathBuf;

/// Appends each panic (time, version, thread, message with its source
/// location, backtrace) to `log`, then runs the default hook.
pub fn install(log: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let report = format!(
            "--- {} RedShell {} ({}) on thread {}\n{info}\n{}\n",
            chrono::Local::now().to_rfc3339(),
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            thread.name().unwrap_or("unnamed"),
            std::backtrace::Backtrace::force_capture(),
        );
        // Best effort: the process is going down whatever happens here.
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            let _ = file.write_all(report.as_bytes());
        }
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_panic_on_any_thread_is_written_down() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("data").join("crash.log");
        super::install(log.clone());
        let thread = std::thread::Builder::new().name("pty-reader".into());
        assert!(thread.spawn(|| panic!("byte index 3 is not a char boundary")).unwrap().join().is_err());
        let _ = std::panic::take_hook();
        let written = std::fs::read_to_string(&log).unwrap();
        assert!(written.contains("on thread pty-reader"), "{written}");
        assert!(written.contains("byte index 3 is not a char boundary"), "{written}");
        assert!(written.contains("src/crash.rs"), "the location is kept: {written}");
    }
}
