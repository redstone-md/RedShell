//! Which sessions ran, from what, and how they ended.

use rusqlite::params;

use super::Store;
use crate::now_ms;

/// A session as recorded when it starts.
pub struct SessionRow<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub profile: Option<&'a str>,
    pub command: &'a str,
    pub cwd: Option<&'a str>,
    pub created_by: i64,
    pub created_at: i64,
}

impl Store {
    pub fn record_session(&self, row: &SessionRow) -> anyhow::Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO sessions (id, kind, profile, command, cwd, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![row.id, row.kind, row.profile, row.command, row.cwd, row.created_by, row.created_at],
            )
            .map(drop)
        })
    }

    pub fn record_session_end(&self, id: &str, exit_code: Option<i32>) -> anyhow::Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE sessions SET ended_at = ?2, exit_code = ?3 WHERE id = ?1 AND ended_at IS NULL",
                params![id, now_ms(), exit_code],
            )
            .map(drop)
        })
    }

    /// Sessions of an earlier run died with it.
    pub fn end_orphaned_sessions(&self) -> anyhow::Result<()> {
        self.with(|c| c.execute("UPDATE sessions SET ended_at = ?1 WHERE ended_at IS NULL", [now_ms()]).map(drop))
    }
}
