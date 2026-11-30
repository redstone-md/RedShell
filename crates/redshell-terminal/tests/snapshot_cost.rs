//! Cost of building a frame snapshot for a large (300x100) grid.
//!
//! The default test uses a very generous bound so it never flakes on slow CI
//! machines; the `#[ignore]`d benchmark prints real numbers
//! (`cargo test --release -p redshell-terminal --test snapshot_cost -- --ignored --nocapture`).

use std::time::{Duration, Instant};

use redshell_terminal::{GridSize, SnapshotOptions, Terminal, TerminalOptions};

const COLS: u16 = 300;
const ROWS: u16 = 100;

/// A 300x100 terminal whose cells change colour every few columns (the worst
/// case for segment merging), plus some wide characters.
fn busy_terminal() -> Terminal {
    let size = GridSize { cols: COLS, rows: ROWS, cell_width: 8, cell_height: 16 };
    let t = Terminal::detached(TerminalOptions { size, ..Default::default() });
    let mut out = Vec::new();
    for row in 0..ROWS as usize {
        out.extend_from_slice(b"\x1b[0m");
        for col in 0..COLS as usize / 3 - 2 {
            let fg = (row * 7 + col) % 256;
            let bg = (row + col * 3) % 256;
            out.extend_from_slice(format!("\x1b[38;5;{fg};48;5;{bg}m").as_bytes());
            out.extend_from_slice(if col % 17 == 0 { "日a".as_bytes() } else { b"abc" });
        }
        if row + 1 < ROWS as usize {
            out.extend_from_slice(b"\r\n");
        }
    }
    t.feed(&out);
    t
}

/// Average time per snapshot over `n` builds.
fn average(t: &Terminal, n: u32) -> Duration {
    let opts = SnapshotOptions { cursor_visible: true, focused: true, ..Default::default() };
    let snap = t.snapshot(opts);
    assert_eq!(snap.lines.len(), ROWS as usize);
    let start = Instant::now();
    for _ in 0..n {
        std::hint::black_box(t.snapshot(opts));
    }
    start.elapsed() / n
}

#[test]
fn large_grid_snapshot_is_cheap() {
    let t = busy_terminal();
    let avg = average(&t, 10);
    // A 60 Hz frame budget is 16 ms; even unoptimised debug builds on a slow
    // runner must stay well inside a few frames.
    assert!(avg < Duration::from_millis(100), "{avg:?} per snapshot");
}

#[test]
#[ignore = "benchmark"]
fn bench_snapshot_300x100() {
    let t = busy_terminal();
    let avg = average(&t, 200);
    println!("300x100 snapshot: {avg:?}");
    // ~1.1 ms in release and ~5 ms in debug on the development machine.
    let budget = Duration::from_millis(if cfg!(debug_assertions) { 25 } else { 4 });
    assert!(avg < budget, "{avg:?} per snapshot");
}
