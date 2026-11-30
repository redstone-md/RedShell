//! Throughput of the recorder under heavy output.
//!
//! The default test pushes a moderate amount with a very generous bound so it
//! never flakes on slow CI machines; the `#[ignore]`d one is the real
//! benchmark (`cargo test --release -p redshell-history --test throughput -- --ignored --nocapture`).

use std::time::{Duration, Instant};

use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, SessionObserver, new_session_id};
use redshell_history::HistoryStore;

fn profile() -> LaunchProfile {
    LaunchProfile {
        id: "shell:bench".into(),
        name: "bench".into(),
        kind: LaunchKind::Shell,
        description: String::new(),
        available: true,
        command: CommandSpec::new("sh"),
    }
}

/// Realistic coloured build-log output, `chunk` bytes per read.
fn output_chunk(chunk: usize) -> Vec<u8> {
    let line = b"\x1b[32m   Compiling\x1b[0m redshell-history v0.1.0 (/src/crates/redshell-history) 0123456789\r\n";
    line.iter().copied().cycle().take(chunk).collect()
}

/// Pushes `total` bytes and returns (elapsed, peak RSS growth in KiB if known).
fn push(total: usize, max_session_mib: u32) -> (Duration, Option<i64>) {
    let tmp = redshell_history::store::tempfile_path::TempPath::new();
    let store = HistoryStore::open(tmp.path(), max_session_mib).unwrap();
    let id = new_session_id();
    let mut rec = store.begin_session(id, &profile(), 300, 100);
    let chunk = output_chunk(4096);
    let rss_before = rss_kib();
    let mut peak = rss_before;
    let start = Instant::now();
    let mut sent = 0;
    while sent < total {
        rec.on_output(&chunk);
        sent += chunk.len();
        if sent % (4 << 20) < chunk.len() {
            peak = peak.max(rss_kib());
        }
    }
    store.flush();
    let elapsed = start.elapsed();
    peak = peak.max(rss_kib());
    let record = store.session(id).unwrap().unwrap();
    let stored = store.load_output(id).unwrap().len() as i64;
    assert_eq!(record.bytes, stored);
    if max_session_mib > 0 {
        assert!(stored <= max_session_mib as i64 * 1024 * 1024);
    }
    assert!(!store.search("Compiling", 5).unwrap().is_empty());
    (elapsed, rss_before.zip(peak).map(|(a, b)| b - a))
}

/// Resident set size of this process (Linux only).
fn rss_kib() -> Option<i64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

#[test]
fn heavy_output_is_recorded_quickly() {
    let total = 8 << 20;
    let (elapsed, _) = push(total, 4);
    let mib_s = total as f64 / (1 << 20) as f64 / elapsed.as_secs_f64();
    // Debug builds on slow CI runners still manage far more than this.
    assert!(mib_s > 2.0, "{mib_s:.1} MiB/s");
}

#[test]
fn queue_is_bounded_when_the_writer_falls_behind() {
    let tmp = redshell_history::store::tempfile_path::TempPath::new();
    let store = HistoryStore::open(tmp.path(), 0).unwrap();
    let limit = 1 << 20;
    store.set_queue_limit(limit);
    let id = new_session_id();
    let mut rec = store.begin_session(id, &profile(), 80, 24);
    let chunk = output_chunk(64 * 1024);
    let total = 64 << 20;
    for _ in 0..total / chunk.len() {
        rec.on_output(&chunk);
        assert!(store.queued_bytes() <= limit, "{}", store.queued_bytes());
    }
    store.flush();
    assert_eq!(store.queued_bytes(), 0);
    // Recording resumes once the writer has caught up.
    rec.on_output(b"tail marker");
    let out = store.load_output(id).unwrap();
    assert!(out.len() <= total + 11);
    assert!(out.ends_with(b"tail marker"));
}

#[test]
#[ignore = "benchmark"]
fn bench_50_mib() {
    let total = 50 << 20;
    let (elapsed, rss) = push(total, 64);
    let mib_s = total as f64 / (1 << 20) as f64 / elapsed.as_secs_f64();
    println!("50 MiB in {elapsed:?}: {mib_s:.1} MiB/s, peak RSS growth {rss:?} KiB");
    assert!(mib_s > 20.0, "{mib_s:.1} MiB/s");
    if let Some(rss) = rss {
        // The writer must keep up: queued output may not pile up in memory.
        assert!(rss < 256 * 1024, "RSS grew by {rss} KiB");
    }
}
