//! The history database.
//!
//! Every byte a session prints is stored as timestamped chunks, so a session
//! can be replayed exactly (scrollback restore, asciicast export). Output is
//! also stripped of escape codes and indexed with FTS5 together with
//! submitted commands and titles, which makes all sessions searchable.
//!
//! Writes go through a dedicated thread that batches them into transactions,
//! so the terminal I/O thread never waits on disk.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use parking_lot::Mutex;
use redshell_core::{LaunchProfile, SessionId, SessionObserver};
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::strip::AnsiStripper;

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS sessions (
    id           TEXT PRIMARY KEY,
    profile_id   TEXT NOT NULL,
    profile_name TEXT NOT NULL,
    kind         TEXT NOT NULL,
    profile_json TEXT NOT NULL,
    title        TEXT NOT NULL,
    cwd          TEXT,
    started_at   INTEGER NOT NULL,
    ended_at     INTEGER,
    exit_code    INTEGER,
    bytes        INTEGER NOT NULL DEFAULT 0,
    cols         INTEGER NOT NULL DEFAULT 80,
    rows         INTEGER NOT NULL DEFAULT 24,
    open_tab     INTEGER NOT NULL DEFAULT 0,
    tab_order    INTEGER NOT NULL DEFAULT 0,
    pinned       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS sessions_started ON sessions(started_at DESC);

CREATE TABLE IF NOT EXISTS chunks (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq        INTEGER NOT NULL,
    ts_ms      INTEGER NOT NULL,
    kind       INTEGER NOT NULL,
    data       BLOB NOT NULL,
    PRIMARY KEY (session_id, seq)
);

CREATE TABLE IF NOT EXISTS commands (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    ts_ms      INTEGER NOT NULL,
    command    TEXT NOT NULL,
    cwd        TEXT
);
CREATE INDEX IF NOT EXISTS commands_session ON commands(session_id);

CREATE VIRTUAL TABLE IF NOT EXISTS search_index USING fts5(
    session_id UNINDEXED,
    kind UNINDEXED,
    ts_ms UNINDEXED,
    body,
    tokenize = 'unicode61'
);
"#;

/// Schema changes made after [`SCHEMA`], oldest first. A database's
/// `user_version` counts the ones applied to it, so each runs once, and a
/// database written by an older RedShell is brought up to date on open.
const MIGRATIONS: &[&str] = &[
    // The open tabs in order: the app's layout of each (JSON of its panes'
    // session ids), the name the user gave it and which one was active.
    // `sessions.open_tab` still marks every session they hold.
    "CREATE TABLE open_tabs (
        position INTEGER PRIMARY KEY,
        layout   TEXT NOT NULL,
        name     TEXT,
        active   INTEGER NOT NULL DEFAULT 0
    );",
];

/// Applies the [`MIGRATIONS`] the database does not have yet.
fn migrate(conn: &mut Connection) -> anyhow::Result<()> {
    let applied: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (version, sql) in MIGRATIONS.iter().enumerate().skip(applied) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migrating the history database to version {}", version + 1))?;
        tx.pragma_update(None, "user_version", version + 1)?;
        tx.commit()?;
    }
    Ok(())
}

/// Chunk kinds stored in `chunks.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ChunkKind {
    Output = 0,
    Input = 1,
    Resize = 2,
}

/// A stored session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: SessionId,
    pub profile: LaunchProfile,
    pub title: String,
    pub cwd: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub bytes: i64,
    pub cols: u16,
    pub rows: u16,
    pub open_tab: bool,
    pub pinned: bool,
}

impl SessionRecord {
    pub fn started(&self) -> chrono::DateTime<chrono::Local> {
        chrono::DateTime::from_timestamp_millis(self.started_at).unwrap_or_default().with_timezone(&chrono::Local)
    }

    pub fn is_live(&self) -> bool {
        self.ended_at.is_none()
    }
}

/// A tab open at exit. `L` is the app's layout of its panes, stored as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedTab<L> {
    pub layout: L,
    /// The name the user gave the tab.
    pub name: Option<String>,
    /// Whether it was the active tab.
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HitKind {
    Output,
    Command,
    Title,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub session: SessionId,
    pub session_title: String,
    pub profile_name: String,
    pub kind: HitKind,
    pub ts_ms: i64,
    /// Snippet with the match wrapped in `[` `]`.
    pub snippet: String,
}

enum WriteOp {
    Begin(Box<SessionRecord>),
    Chunk { session: SessionId, kind: ChunkKind, ts_ms: i64, data: Vec<u8> },
    Command { session: SessionId, ts_ms: i64, command: String, cwd: Option<String> },
    Title { session: SessionId, title: String },
    Cwd { session: SessionId, cwd: String },
    Resize { session: SessionId, cols: u16, rows: u16 },
    End { session: SessionId, ts_ms: i64, exit_code: Option<i32> },
    Flush(Sender<()>),
}

/// Thread-safe handle to the history database.
pub struct HistoryStore {
    path: PathBuf,
    reader: Mutex<Connection>,
    tx: Sender<WriteOp>,
    max_session_bytes: i64,
    queue: Arc<QueueBudget>,
}

/// Default cap on output bytes waiting for the writer thread.
pub const DEFAULT_QUEUE_LIMIT: usize = 64 * 1024 * 1024;

/// Bytes queued for the writer thread, shared by all recorders.
///
/// The terminal reader can produce output faster than SQLite indexes it
/// (`cat` of a multi-gigabyte log). Recorders must never block the I/O thread,
/// so beyond `limit` queued bytes they drop chunks instead of letting the
/// queue, and memory, grow without bound.
#[derive(Debug)]
struct QueueBudget {
    queued: AtomicUsize,
    limit: AtomicUsize,
}

impl QueueBudget {
    fn try_reserve(&self, n: usize) -> bool {
        let limit = self.limit.load(Ordering::Relaxed);
        let mut current = self.queued.load(Ordering::Acquire);
        loop {
            if current + n > limit {
                return false;
            }
            match self.queued.compare_exchange_weak(current, current + n, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    fn release(&self, n: usize) {
        self.queued.fetch_sub(n, Ordering::AcqRel);
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl HistoryStore {
    pub fn open(path: &Path, max_session_mib: u32) -> anyhow::Result<Arc<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        writer.execute_batch(SCHEMA)?;
        migrate(&mut writer)?;
        // Sessions still marked live belong to a previous run that crashed or
        // was killed; close them out.
        writer.execute("UPDATE sessions SET ended_at = started_at WHERE ended_at IS NULL AND open_tab = 0", [])?;
        let reader = Connection::open(path)?;
        reader.execute_batch("PRAGMA foreign_keys = ON;")?;
        let (tx, rx) = unbounded();
        let max_session_bytes = max_session_mib as i64 * 1024 * 1024;
        let queue = Arc::new(QueueBudget { queued: AtomicUsize::new(0), limit: AtomicUsize::new(DEFAULT_QUEUE_LIMIT) });
        let writer_queue = queue.clone();
        std::thread::Builder::new()
            .name("redshell-history".into())
            .spawn(move || Writer::new(writer, max_session_bytes, writer_queue).run(rx))?;
        Ok(Arc::new(Self { path: path.to_owned(), reader: Mutex::new(reader), tx, max_session_bytes, queue }))
    }

    /// In-memory store for tests (single connection shared via a temp file).
    pub fn open_temp() -> anyhow::Result<(Arc<Self>, tempfile_path::TempPath)> {
        let tmp = tempfile_path::TempPath::new();
        let store = Self::open(tmp.path(), 64)?;
        Ok((store, tmp))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn max_session_bytes(&self) -> i64 {
        self.max_session_bytes
    }

    /// Output/input bytes recorded but not yet written.
    pub fn queued_bytes(&self) -> usize {
        self.queue.queued.load(Ordering::Acquire)
    }

    /// Changes the cap on queued bytes (see [`DEFAULT_QUEUE_LIMIT`]).
    pub fn set_queue_limit(&self, bytes: usize) {
        self.queue.limit.store(bytes, Ordering::Relaxed);
    }

    /// Registers a new session and returns the observer that records it.
    pub fn begin_session(self: &Arc<Self>, id: SessionId, profile: &LaunchProfile, cols: u16, rows: u16) -> Recorder {
        let record = SessionRecord {
            id,
            profile: profile.clone(),
            title: profile.name.clone(),
            cwd: profile.command.cwd.as_ref().map(|p| p.display().to_string()),
            started_at: now_ms(),
            ended_at: None,
            exit_code: None,
            bytes: 0,
            cols,
            rows,
            open_tab: true,
            pinned: false,
        };
        let _ = self.tx.send(WriteOp::Begin(Box::new(record)));
        Recorder {
            id,
            tx: self.tx.clone(),
            queue: self.queue.clone(),
            dropped: 0,
            cwd: None,
            last_command: String::new(),
        }
    }

    /// Blocks until all queued writes are committed.
    pub fn flush(&self) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        if self.tx.send(WriteOp::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
    }

    fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
        let id: String = row.get("id")?;
        let profile_json: String = row.get("profile_json")?;
        Ok(SessionRecord {
            id: id.parse().unwrap_or_default(),
            profile: serde_json::from_str(&profile_json).unwrap_or_default(),
            title: row.get("title")?,
            cwd: row.get("cwd")?,
            started_at: row.get("started_at")?,
            ended_at: row.get("ended_at")?,
            exit_code: row.get("exit_code")?,
            bytes: row.get("bytes")?,
            cols: row.get::<_, i64>("cols")? as u16,
            rows: row.get::<_, i64>("rows")? as u16,
            open_tab: row.get::<_, i64>("open_tab")? != 0,
            pinned: row.get::<_, i64>("pinned")? != 0,
        })
    }

    /// Most recent sessions first.
    pub fn list_sessions(&self, limit: usize, offset: usize) -> anyhow::Result<Vec<SessionRecord>> {
        let conn = self.reader.lock();
        let mut stmt =
            conn.prepare_cached("SELECT * FROM sessions ORDER BY pinned DESC, started_at DESC LIMIT ?1 OFFSET ?2")?;
        let rows = stmt.query_map(params![limit as i64, offset as i64], Self::row_to_record)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn session(&self, id: SessionId) -> anyhow::Result<Option<SessionRecord>> {
        let conn = self.reader.lock();
        Ok(conn.query_row("SELECT * FROM sessions WHERE id = ?1", [id.to_string()], Self::row_to_record).optional()?)
    }

    /// Sessions that were open as tabs when the app last exited, in tab order.
    pub fn open_tabs(&self) -> anyhow::Result<Vec<SessionRecord>> {
        let conn = self.reader.lock();
        let mut stmt =
            conn.prepare_cached("SELECT * FROM sessions WHERE open_tab = 1 ORDER BY tab_order, started_at")?;
        let rows = stmt.query_map([], Self::row_to_record)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tabs saved by [`Self::set_open_tabs`], in order. Empty for a
    /// database last written by a RedShell that did not save tabs; a tab
    /// whose layout no longer parses as `L` is left out.
    pub fn saved_tabs<L: DeserializeOwned>(&self) -> anyhow::Result<Vec<SavedTab<L>>> {
        let conn = self.reader.lock();
        let mut stmt = conn.prepare_cached("SELECT layout, name, active FROM open_tabs ORDER BY position")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)? != 0))
        })?;
        let mut tabs = Vec::new();
        for row in rows {
            let (layout, name, active) = row?;
            match serde_json::from_str(&layout) {
                Ok(layout) => tabs.push(SavedTab { layout, name, active }),
                Err(err) => log::warn!("history: skipping a saved tab: {err}"),
            }
        }
        Ok(tabs)
    }

    /// Records the open tabs (in order) and the sessions they hold.
    pub fn set_open_tabs<L: Serialize>(&self, sessions: &[SessionId], tabs: &[SavedTab<L>]) -> anyhow::Result<()> {
        let layouts = tabs.iter().map(|t| serde_json::to_string(&t.layout)).collect::<Result<Vec<_>, _>>()?;
        self.flush();
        let mut conn = self.reader.lock();
        let tx = conn.transaction()?;
        tx.execute("UPDATE sessions SET open_tab = 0 WHERE open_tab = 1", [])?;
        for (i, id) in sessions.iter().enumerate() {
            tx.execute(
                "UPDATE sessions SET open_tab = 1, tab_order = ?2 WHERE id = ?1",
                params![id.to_string(), i as i64],
            )?;
        }
        tx.execute("DELETE FROM open_tabs", [])?;
        for (i, (tab, layout)) in tabs.iter().zip(layouts).enumerate() {
            tx.execute(
                "INSERT INTO open_tabs (position, layout, name, active) VALUES (?1, ?2, ?3, ?4)",
                params![i as i64, layout, tab.name, tab.active],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_pinned(&self, id: SessionId, pinned: bool) -> anyhow::Result<()> {
        self.flush();
        self.reader
            .lock()
            .execute("UPDATE sessions SET pinned = ?2 WHERE id = ?1", params![id.to_string(), pinned as i64])?;
        Ok(())
    }

    pub fn set_cwd(&self, id: SessionId, cwd: &str) {
        let _ = self.tx.send(WriteOp::Cwd { session: id, cwd: cwd.to_owned() });
    }

    pub fn rename(&self, id: SessionId, title: &str) -> anyhow::Result<()> {
        let _ = self.tx.send(WriteOp::Title { session: id, title: title.to_owned() });
        Ok(())
    }

    /// Every recorded output byte of a session, in order.
    pub fn load_output(&self, id: SessionId) -> anyhow::Result<Vec<u8>> {
        self.flush();
        let conn = self.reader.lock();
        let mut stmt =
            conn.prepare_cached("SELECT data FROM chunks WHERE session_id = ?1 AND kind = 0 ORDER BY seq")?;
        let mut out = Vec::new();
        let mut rows = stmt.query([id.to_string()])?;
        while let Some(row) = rows.next()? {
            let data: Vec<u8> = row.get(0)?;
            out.extend_from_slice(&data);
        }
        Ok(out)
    }

    /// Commands submitted in a session, oldest first.
    pub fn commands(&self, id: SessionId) -> anyhow::Result<Vec<(i64, String)>> {
        self.flush();
        let conn = self.reader.lock();
        let mut stmt = conn.prepare_cached("SELECT ts_ms, command FROM commands WHERE session_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map([id.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Full-text search over output, commands and titles of all sessions.
    /// Call [`Self::flush`] first if the very latest output must be included.
    pub fn search(&self, query: &str, limit: usize) -> anyhow::Result<Vec<SearchHit>> {
        let Some(fts) = fts_query(query) else { return Ok(Vec::new()) };
        let conn = self.reader.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, s.title, s.profile_name, i.kind, i.ts_ms,
                    snippet(search_index, 3, '[', ']', '…', 12)
             FROM search_index i JOIN sessions s ON s.id = i.session_id
             WHERE search_index MATCH ?1
             ORDER BY bm25(search_index), i.ts_ms DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts, limit as i64], |r| {
            let id: String = r.get(0)?;
            let kind: i64 = r.get(3)?;
            Ok(SearchHit {
                session: id.parse().unwrap_or_default(),
                session_title: r.get(1)?,
                profile_name: r.get(2)?,
                kind: match kind {
                    1 => HitKind::Command,
                    2 => HitKind::Title,
                    _ => HitKind::Output,
                },
                ts_ms: r.get(4)?,
                snippet: r.get::<_, String>(5)?.replace('\n', " ⏎ "),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete_session(&self, id: SessionId) -> anyhow::Result<()> {
        self.flush();
        let conn = self.reader.lock();
        conn.execute("DELETE FROM search_index WHERE session_id = ?1", [id.to_string()])?;
        conn.execute("DELETE FROM sessions WHERE id = ?1", [id.to_string()])?;
        Ok(())
    }

    /// Deletes ended, unpinned sessions older than `days`.
    pub fn prune(&self, days: u32) -> anyhow::Result<usize> {
        if days == 0 {
            return Ok(0);
        }
        self.flush();
        let cutoff = now_ms() - days as i64 * 86_400_000;
        let conn = self.reader.lock();
        // Age is measured from the end of a session (a week-long session that
        // ended yesterday is recent), and live sessions are never touched.
        const PRUNABLE: &str =
            "ended_at IS NOT NULL AND COALESCE(ended_at, started_at) < ?1 AND pinned = 0 AND open_tab = 0";
        conn.execute(
            &format!("DELETE FROM search_index WHERE session_id IN (SELECT id FROM sessions WHERE {PRUNABLE})"),
            [cutoff],
        )?;
        Ok(conn.execute(&format!("DELETE FROM sessions WHERE {PRUNABLE}"), [cutoff])?)
    }

    /// Writes an [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) file.
    pub fn export_asciicast(&self, id: SessionId, path: &Path) -> anyhow::Result<()> {
        use std::io::Write as _;
        self.flush();
        let record = self.session(id)?.context("unknown session")?;
        let conn = self.reader.lock();
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let header = serde_json::json!({
            "version": 2,
            "width": record.cols,
            "height": record.rows,
            "timestamp": record.started_at / 1000,
            "title": record.title,
        });
        writeln!(file, "{header}")?;
        let mut stmt = conn.prepare("SELECT ts_ms, kind, data FROM chunks WHERE session_id = ?1 ORDER BY seq")?;
        let mut rows = stmt.query([id.to_string()])?;
        let (mut utf8_out, mut utf8_in) = (Utf8Carry::default(), Utf8Carry::default());
        while let Some(row) = rows.next()? {
            let ts: i64 = row.get(0)?;
            let kind: i64 = row.get(1)?;
            let data: Vec<u8> = row.get(2)?;
            let t = (ts - record.started_at).max(0) as f64 / 1000.0;
            // Chunks are cut at arbitrary byte offsets; carry incomplete UTF-8
            // sequences over to the next chunk of the same stream instead of
            // turning each half into U+FFFD.
            let (code, payload) = match kind {
                0 => ("o", utf8_out.decode(&data)),
                1 => ("i", utf8_in.decode(&data)),
                _ => ("r", String::from_utf8_lossy(&data).into_owned()),
            };
            if !payload.is_empty() {
                writeln!(file, "{}", serde_json::json!([t, code, payload]))?;
            }
        }
        file.flush()?;
        Ok(())
    }
}

/// Decodes a byte stream chunk by chunk, keeping a UTF-8 sequence that is
/// split across chunks intact.
#[derive(Default)]
struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    fn decode(&mut self, data: &[u8]) -> String {
        self.pending.extend_from_slice(data);
        let keep = incomplete_utf8_tail(&self.pending);
        let tail = self.pending.split_off(self.pending.len() - keep);
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending = tail;
        text
    }
}

/// Length of a truncated multi-byte sequence at the end of `bytes` (0..=3).
fn incomplete_utf8_tail(bytes: &[u8]) -> usize {
    for i in 1..=bytes.len().min(3) {
        let b = bytes[bytes.len() - i];
        if b & 0xC0 == 0x80 {
            continue; // continuation byte, keep looking for the lead byte
        }
        let needed = match b {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => return 0,
        };
        return if needed > i { i } else { 0 };
    }
    0
}

/// Turns free text into a safe FTS5 prefix query: every word must match.
fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        // Quotes would end the FTS string and NUL terminates it early.
        .map(|t| t.chars().filter(|c| *c != '"' && !c.is_control()).collect::<String>())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Records one session; handed to the terminal engine as its observer.
pub struct Recorder {
    id: SessionId,
    tx: Sender<WriteOp>,
    queue: Arc<QueueBudget>,
    /// Bytes dropped since the queue last had room.
    dropped: usize,
    cwd: Option<String>,
    last_command: String,
}

impl Recorder {
    pub fn id(&self) -> SessionId {
        self.id
    }

    fn send_chunk(&mut self, kind: ChunkKind, bytes: &[u8]) {
        if !self.queue.try_reserve(bytes.len()) {
            if self.dropped == 0 {
                log::warn!("history writer is behind; not recording output of session {} for now", self.id);
            }
            self.dropped += bytes.len();
            return;
        }
        if self.dropped > 0 {
            log::warn!("history: {} bytes of session {} were not recorded", self.dropped, self.id);
            self.dropped = 0;
        }
        let op = WriteOp::Chunk { session: self.id, kind, ts_ms: now_ms(), data: bytes.to_vec() };
        if self.tx.send(op).is_err() {
            self.queue.release(bytes.len());
        }
    }
}

impl SessionObserver for Recorder {
    fn on_output(&mut self, bytes: &[u8]) {
        self.send_chunk(ChunkKind::Output, bytes);
    }

    fn on_input(&mut self, bytes: &[u8]) {
        self.send_chunk(ChunkKind::Input, bytes);
    }

    fn on_resize(&mut self, cols: u16, rows: u16) {
        let _ = self.tx.send(WriteOp::Resize { session: self.id, cols, rows });
        // Through send_chunk, so the writer's release of these bytes is
        // matched by a reservation (otherwise the queue counter underflows).
        self.send_chunk(ChunkKind::Resize, format!("{cols}x{rows}").as_bytes());
    }

    fn on_title(&mut self, title: &str) {
        let _ = self.tx.send(WriteOp::Title { session: self.id, title: title.to_owned() });
    }

    fn on_cwd(&mut self, cwd: &str) {
        self.cwd = Some(cwd.to_owned());
        let _ = self.tx.send(WriteOp::Cwd { session: self.id, cwd: cwd.to_owned() });
    }

    fn on_command(&mut self, command: &str) {
        if command == self.last_command {
            return;
        }
        self.last_command = command.to_owned();
        let _ = self.tx.send(WriteOp::Command {
            session: self.id,
            ts_ms: now_ms(),
            command: command.to_owned(),
            cwd: self.cwd.clone(),
        });
    }

    fn on_exit(&mut self, code: Option<i32>) {
        let _ = self.tx.send(WriteOp::End { session: self.id, ts_ms: now_ms(), exit_code: code });
    }
}

/// Per-session state kept by the writer thread.
struct OpenSession {
    seq: i64,
    bytes: i64,
    stripper: AnsiStripper,
    text: String,
    text_ts: i64,
}

struct Writer {
    conn: Connection,
    sessions: HashMap<SessionId, OpenSession>,
    max_bytes: i64,
    queue: Arc<QueueBudget>,
}

const TEXT_FLUSH_BYTES: usize = 8 * 1024;
const BATCH_WINDOW: Duration = Duration::from_millis(250);
const MAX_BATCH: usize = 4096;

impl Writer {
    fn new(conn: Connection, max_bytes: i64, queue: Arc<QueueBudget>) -> Self {
        Self { conn, sessions: Default::default(), max_bytes, queue }
    }

    fn run(mut self, rx: Receiver<WriteOp>) {
        loop {
            let first = match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(op) => op,
                Err(RecvTimeoutError::Timeout) => {
                    self.flush_all_text();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // A flush request ends the batch at once: waiting out the batch
            // window would make every `flush()` (and so every read that
            // needs fresh data) take a quarter of a second.
            let mut done = matches!(first, WriteOp::Flush(_));
            let mut batch = vec![first];
            let deadline = Instant::now() + BATCH_WINDOW;
            while !done && let Ok(op) = rx.recv_deadline(deadline) {
                done = matches!(op, WriteOp::Flush(_)) || batch.len() >= MAX_BATCH;
                batch.push(op);
            }
            if let Err(err) = self.apply(batch) {
                log::error!("history write failed: {err:#}");
            }
        }
        self.flush_all_text();
    }

    fn apply(&mut self, batch: Vec<WriteOp>) -> anyhow::Result<()> {
        let mut acks = Vec::new();
        let mut dirty = HashSet::new();
        let tx = self.conn.transaction()?;
        for op in batch {
            if let WriteOp::Flush(ack) = op {
                for (id, s) in self.sessions.iter_mut() {
                    let text = std::mem::take(&mut s.text);
                    if let Err(err) = index(&tx, *id, HitKind::Output, s.text_ts, &text) {
                        log::error!("history index failed: {err:#}");
                    }
                }
                acks.push(ack);
                continue;
            }
            // One failing operation (e.g. output of a session whose row was
            // deleted meanwhile) must not roll back everything else in the
            // batch: a failed statement leaves the transaction usable.
            if let WriteOp::Chunk { data, .. } = &op {
                self.queue.release(data.len());
            }
            let session = op.session();
            if let Err(err) = apply_op(&tx, &mut self.sessions, &mut dirty, self.max_bytes, op) {
                log::warn!("history write for session {session:?} failed: {err:#}");
                if let Some(id) = session
                    && !session_exists(&tx, id)
                {
                    // Deleted while live: stop recording it.
                    self.sessions.remove(&id);
                    dirty.remove(&id);
                }
            }
        }
        for id in dirty {
            if let Some(s) = self.sessions.get(&id) {
                tx.execute("UPDATE sessions SET bytes = ?2 WHERE id = ?1", params![id.to_string(), s.bytes])?;
            }
        }
        tx.commit()?;
        for ack in acks {
            let _ = ack.send(());
        }
        Ok(())
    }

    fn flush_all_text(&mut self) {
        let pending: Vec<(SessionId, i64, String)> = self
            .sessions
            .iter_mut()
            .filter(|(_, s)| !s.text.is_empty())
            .map(|(id, s)| (*id, s.text_ts, std::mem::take(&mut s.text)))
            .collect();
        for (id, ts, text) in pending {
            if let Err(err) = index(&self.conn, id, HitKind::Output, ts, &text) {
                log::error!("history index failed: {err:#}");
            }
        }
    }
}

impl WriteOp {
    fn session(&self) -> Option<SessionId> {
        match self {
            Self::Begin(r) => Some(r.id),
            Self::Chunk { session, .. }
            | Self::Command { session, .. }
            | Self::Title { session, .. }
            | Self::Cwd { session, .. }
            | Self::Resize { session, .. }
            | Self::End { session, .. } => Some(*session),
            Self::Flush(_) => None,
        }
    }
}

fn session_exists(conn: &Connection, id: SessionId) -> bool {
    conn.query_row("SELECT 1 FROM sessions WHERE id = ?1", [id.to_string()], |_| Ok(()))
        .optional()
        .ok()
        .flatten()
        .is_some()
}

/// Applies one non-flush operation inside the writer's transaction.
fn apply_op(
    tx: &Connection,
    sessions: &mut HashMap<SessionId, OpenSession>,
    dirty: &mut HashSet<SessionId>,
    max_bytes: i64,
    op: WriteOp,
) -> anyhow::Result<()> {
    match op {
        WriteOp::Begin(r) => {
            tx.execute(
                        "INSERT INTO sessions
                            (id, profile_id, profile_name, kind, profile_json, title, cwd, started_at, cols, rows, open_tab)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)
                         ON CONFLICT(id) DO UPDATE SET
                            ended_at = NULL, exit_code = NULL, open_tab = 1, cols = excluded.cols, rows = excluded.rows",
                        params![
                            r.id.to_string(),
                            r.profile.id,
                            r.profile.name,
                            r.profile.kind.label(),
                            serde_json::to_string(&r.profile)?,
                            r.title,
                            r.cwd,
                            r.started_at,
                            r.cols,
                            r.rows
                        ],
                    )?;
            let seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), -1) + 1 FROM chunks WHERE session_id = ?1",
                [r.id.to_string()],
                |row| row.get(0),
            )?;
            let bytes: i64 =
                tx.query_row("SELECT bytes FROM sessions WHERE id = ?1", [r.id.to_string()], |row| row.get(0))?;
            if seq == 0 {
                index(tx, r.id, HitKind::Title, r.started_at, &r.title)?;
            }
            sessions.insert(
                r.id,
                OpenSession {
                    seq,
                    bytes,
                    stripper: AnsiStripper::default(),
                    text: String::new(),
                    text_ts: r.started_at,
                },
            );
        }
        WriteOp::Chunk { session, kind, ts_ms, data } => {
            let Some(s) = sessions.get_mut(&session) else { return Ok(()) };
            tx.prepare_cached("INSERT INTO chunks (session_id, seq, ts_ms, kind, data) VALUES (?1, ?2, ?3, ?4, ?5)")?
                .execute(params![session.to_string(), s.seq, ts_ms, kind as i64, data])?;
            s.seq += 1;
            if kind == ChunkKind::Output {
                s.bytes += data.len() as i64;
                if s.text.is_empty() {
                    s.text_ts = ts_ms;
                }
                s.stripper.push(&data, &mut s.text);
                if s.text.len() >= TEXT_FLUSH_BYTES {
                    let text = std::mem::take(&mut s.text);
                    index(tx, session, HitKind::Output, s.text_ts, &text)?;
                }
                if max_bytes > 0 && s.bytes > max_bytes {
                    s.bytes = trim(tx, session, max_bytes)?;
                }
                // `sessions.bytes` is written once per batch (after any
                // trim), not once per chunk.
                dirty.insert(session);
            }
        }
        WriteOp::Command { session, ts_ms, command, cwd } => {
            tx.execute(
                "INSERT INTO commands (session_id, ts_ms, command, cwd) VALUES (?1, ?2, ?3, ?4)",
                params![session.to_string(), ts_ms, command, cwd],
            )?;
            index(tx, session, HitKind::Command, ts_ms, &command)?;
        }
        WriteOp::Title { session, title } => {
            let changed = tx.execute(
                "UPDATE sessions SET title = ?2 WHERE id = ?1 AND title != ?2",
                params![session.to_string(), title],
            )?;
            if changed > 0 {
                index(tx, session, HitKind::Title, now_ms(), &title)?;
            }
        }
        WriteOp::Cwd { session, cwd } => {
            tx.execute("UPDATE sessions SET cwd = ?2 WHERE id = ?1", params![session.to_string(), cwd])?;
        }
        WriteOp::Resize { session, cols, rows } => {
            tx.execute(
                "UPDATE sessions SET cols = ?2, rows = ?3 WHERE id = ?1",
                params![session.to_string(), cols, rows],
            )?;
        }
        WriteOp::End { session, ts_ms, exit_code } => {
            if let Some(mut s) = sessions.remove(&session) {
                let text = std::mem::take(&mut s.text);
                index(tx, session, HitKind::Output, s.text_ts, &text)?;
                tx.execute("UPDATE sessions SET bytes = ?2 WHERE id = ?1", params![session.to_string(), s.bytes])?;
            }
            dirty.remove(&session);
            tx.execute(
                "UPDATE sessions SET ended_at = ?2, exit_code = ?3 WHERE id = ?1",
                params![session.to_string(), ts_ms, exit_code],
            )?;
        }
        WriteOp::Flush(_) => {}
    }
    Ok(())
}

fn index(conn: &Connection, session: SessionId, kind: HitKind, ts_ms: i64, text: &str) -> rusqlite::Result<()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let kind = match kind {
        HitKind::Output => 0,
        HitKind::Command => 1,
        HitKind::Title => 2,
    };
    conn.prepare_cached("INSERT INTO search_index (session_id, kind, ts_ms, body) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![session.to_string(), kind, ts_ms, text])?;
    Ok(())
}

/// Drops the oldest output chunks until the session fits in `max` bytes.
fn trim(conn: &Connection, session: SessionId, max: i64) -> rusqlite::Result<i64> {
    let id = session.to_string();
    let mut stmt =
        conn.prepare_cached("SELECT seq, length(data) FROM chunks WHERE session_id = ?1 AND kind = 0 ORDER BY seq")?;
    let sizes: Vec<(i64, i64)> = stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let total: i64 = sizes.iter().map(|(_, s)| s).sum();
    let mut excess = total - max * 3 / 4;
    let mut remaining = total;
    let mut cut = None;
    for (seq, size) in sizes {
        if excess <= 0 {
            break;
        }
        excess -= size;
        remaining -= size;
        cut = Some(seq);
    }
    if let Some(seq) = cut {
        conn.execute("DELETE FROM chunks WHERE session_id = ?1 AND seq <= ?2", params![id, seq])?;
    }
    Ok(remaining)
}

/// Minimal temp-file helper so tests don't need an extra dependency at runtime.
pub mod tempfile_path {
    use std::path::{Path, PathBuf};

    pub struct TempPath(PathBuf);

    impl TempPath {
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            let name = format!("redshell-history-{}.sqlite3", uuid::Uuid::new_v4());
            Self(std::env::temp_dir().join(name))
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempPath {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }
}

#[cfg(test)]
mod migration_tests {
    use redshell_core::new_session_id;

    use super::*;

    fn user_version(path: &Path) -> usize {
        Connection::open(path).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap()
    }

    /// A database as RedShell 0.0.1 left it (its `sessions` table, no
    /// `user_version`), with one session open as a tab.
    fn old_database(path: &Path) -> SessionId {
        let id = new_session_id();
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                id           TEXT PRIMARY KEY,
                profile_id   TEXT NOT NULL,
                profile_name TEXT NOT NULL,
                kind         TEXT NOT NULL,
                profile_json TEXT NOT NULL,
                title        TEXT NOT NULL,
                cwd          TEXT,
                started_at   INTEGER NOT NULL,
                ended_at     INTEGER,
                exit_code    INTEGER,
                bytes        INTEGER NOT NULL DEFAULT 0,
                cols         INTEGER NOT NULL DEFAULT 80,
                rows         INTEGER NOT NULL DEFAULT 24,
                open_tab     INTEGER NOT NULL DEFAULT 0,
                tab_order    INTEGER NOT NULL DEFAULT 0,
                pinned       INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, profile_id, profile_name, kind, profile_json, title, started_at, open_tab)
             VALUES (?1, 'shell:bash', 'bash', 'shell', '{}', 'old', 1, 1)",
            [id.to_string()],
        )
        .unwrap();
        id
    }

    #[test]
    fn an_old_database_is_migrated_and_keeps_its_open_tabs() {
        let tmp = tempfile_path::TempPath::new();
        let id = old_database(tmp.path());
        assert_eq!(user_version(tmp.path()), 0);

        let store = HistoryStore::open(tmp.path(), 64).unwrap();
        assert_eq!(user_version(tmp.path()), MIGRATIONS.len());
        assert_eq!(store.open_tabs().unwrap().iter().map(|r| r.id).collect::<Vec<_>>(), [id]);
        assert!(store.saved_tabs::<Vec<SessionId>>().unwrap().is_empty(), "no layout was saved before");

        let tab = SavedTab { layout: vec![id], name: Some("build".to_owned()), active: true };
        store.set_open_tabs(&[id], std::slice::from_ref(&tab)).unwrap();
        drop(store);

        // Opening again applies nothing twice and keeps what was saved.
        let store = HistoryStore::open(tmp.path(), 64).unwrap();
        assert_eq!(user_version(tmp.path()), MIGRATIONS.len());
        assert_eq!(store.saved_tabs::<Vec<SessionId>>().unwrap(), [tab]);
    }

    #[test]
    fn saved_tabs_replace_the_previous_ones_in_order() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let tab = |layout: &str, active| SavedTab { layout: layout.to_owned(), name: None, active };
        store.set_open_tabs(&[], &[tab("a", false), tab("b", true), tab("c", false)]).unwrap();
        store.set_open_tabs(&[], &[tab("c", true), tab("a", false)]).unwrap();
        assert_eq!(store.saved_tabs::<String>().unwrap(), [tab("c", true), tab("a", false)]);
        // A layout of another shape is skipped, not an error.
        assert!(store.saved_tabs::<u32>().unwrap().is_empty());
    }
}

#[cfg(test)]
mod queue_tests {
    use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, SessionObserver, new_session_id};

    use super::*;

    #[test]
    fn resize_chunks_keep_the_queue_budget_balanced() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let profile = LaunchProfile {
            id: "shell:test".into(),
            name: "test".into(),
            kind: LaunchKind::Shell,
            description: String::new(),
            available: true,
            command: CommandSpec::new("sh"),
        };
        let mut rec = store.begin_session(new_session_id(), &profile, 80, 24);
        rec.on_output(b"hello\r\n");
        rec.on_resize(100, 30);
        rec.on_resize(120, 40);
        store.flush();
        assert_eq!(store.queue.queued.load(Ordering::Acquire), 0);
    }
}
