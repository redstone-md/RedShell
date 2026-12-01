//! # redshell-history
//!
//! Perfect session history: raw output is recorded byte-for-byte with
//! timestamps (replay, scrollback restore, asciicast export), and stripped
//! text, submitted commands and titles are indexed with SQLite FTS5 so every
//! session ever opened is searchable in milliseconds.

pub mod store;
pub mod strip;

pub use store::{HistoryStore, HitKind, Recorder, SavedTab, SearchHit, SessionRecord, now_ms};
pub use strip::{AnsiStripper, strip_ansi};

#[cfg(test)]
mod tests {
    use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, SessionId, SessionObserver, new_session_id};

    use super::*;

    fn profile() -> LaunchProfile {
        LaunchProfile {
            id: "shell:bash".into(),
            name: "bash".into(),
            kind: LaunchKind::Shell,
            description: String::new(),
            available: true,
            command: CommandSpec::new("bash"),
        }
    }

    #[test]
    fn record_search_replay_restore() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        rec.on_output(b"\x1b[32mcompiling\x1b[0m redshell v0.1.0\r\n");
        rec.on_command("cargo build --release");
        rec.on_title("~/RedShell");
        rec.on_output(b"Finished release\r\n");

        store.flush();
        let hits = store.search("redsh", 10).unwrap();
        assert!(hits.iter().any(|h| h.kind == HitKind::Output && h.snippet.contains("[redshell]")), "{hits:?}");
        let hits = store.search("cargo build", 10).unwrap();
        assert!(hits.iter().any(|h| h.kind == HitKind::Command));

        let bytes = store.load_output(id).unwrap();
        assert!(bytes.starts_with(b"\x1b[32mcompiling"));
        assert!(bytes.ends_with(b"Finished release\r\n"));

        store.set_open_tabs::<()>(&[id], &[]).unwrap();
        let open = store.open_tabs().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].title, "~/RedShell");
        assert_eq!(store.commands(id).unwrap()[0].1, "cargo build --release");

        rec.on_exit(Some(0));
        store.flush();
        let s = store.session(id).unwrap().unwrap();
        assert_eq!(s.exit_code, Some(0));
        assert!(!s.is_live());
    }

    #[test]
    fn resumed_session_appends() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        rec.on_output(b"first ");
        rec.on_exit(Some(0));
        store.flush();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        rec.on_output(b"second");
        assert_eq!(store.load_output(id).unwrap(), b"first second");
        assert!(store.session(id).unwrap().unwrap().is_live());
    }

    #[test]
    fn asciicast_export() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 100, 30);
        rec.on_output(b"hello");
        store.flush();
        let out = std::env::temp_dir().join(format!("{id}.cast"));
        store.export_asciicast(id, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        let mut lines = text.lines();
        assert!(lines.next().unwrap().contains("\"version\":2"));
        assert!(lines.next().unwrap().contains("\"o\",\"hello\""));
    }

    #[test]
    fn empty_query_is_empty() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        assert!(store.search("  \"  ", 10).unwrap().is_empty());
    }

    #[test]
    fn search_accepts_any_user_text() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        rec.on_output("grep -rn \"TODO\" src/ | wc -l\r\nnaïve café 日本語 C++ AND/OR\r\n".as_bytes());
        store.flush();
        let tricky = [
            "-rn",
            "--",
            "---",
            "*",
            "TODO*",
            "\"TODO\"",
            "a\"b",
            "(",
            ")",
            "NOT",
            "AND",
            "OR",
            "NEAR(a b)",
            "^grep",
            "body:grep",
            "src/",
            "C++",
            "{x}",
            "naïve",
            "café",
            "日本語",
            "🦀",
            "'",
            "\\",
            ".",
            ":",
            "+",
            "a\u{0}b",
        ];
        for q in tricky {
            assert!(store.search(q, 10).is_ok(), "query {q:?} errored: {:?}", store.search(q, 10));
        }
        let found = |q: &str| !store.search(q, 10).unwrap().is_empty();
        assert!(found("-rn"));
        assert!(found("\"TODO\""));
        assert!(found("naïve café"));
        assert!(found("C++"));
        assert!(found("src/ wc"));
        assert!(found("AND"), "FTS operators are searched as plain words");
        assert!(!found("zzzz"));
    }

    #[test]
    fn flush_does_not_wait_for_batch_window() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        store.flush();
        for _ in 0..5 {
            rec.on_output(b"x");
            let start = std::time::Instant::now();
            store.flush();
            // The batch window is 250 ms; an immediate ack is far below that.
            assert!(start.elapsed() < std::time::Duration::from_millis(200), "{:?}", start.elapsed());
        }
        assert_eq!(store.load_output(id).unwrap(), b"xxxxx");
    }

    #[test]
    fn deleting_a_live_session_does_not_drop_other_writes() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let (a, b) = (new_session_id(), new_session_id());
        let mut rec_a = store.begin_session(a, &profile(), 80, 24);
        let mut rec_b = store.begin_session(b, &profile(), 80, 24);
        rec_b.on_output(b"doomed ");
        store.delete_session(b).unwrap();
        // These land in one batch; b's row is gone, so its inserts fail.
        rec_a.on_output(b"kept ");
        rec_b.on_output(b"orphan ");
        rec_b.on_command("ls");
        rec_a.on_output(b"also kept");
        store.flush();
        assert_eq!(store.load_output(a).unwrap(), b"kept also kept");
        assert!(store.session(b).unwrap().is_none());
        assert!(store.load_output(b).unwrap().is_empty());
    }

    #[test]
    fn trim_keeps_byte_count_consistent() {
        let tmp = store::tempfile_path::TempPath::new();
        let store = HistoryStore::open(tmp.path(), 1).unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        let chunk = vec![b'a'; 64 * 1024];
        // 47 x 64 KiB: the last chunk is the one that triggers a trim.
        for _ in 0..47 {
            rec.on_output(&chunk);
        }
        store.flush();
        let stored = store.load_output(id).unwrap().len() as i64;
        assert!(stored > 0 && stored <= 1024 * 1024, "{stored}");
        assert_eq!(store.session(id).unwrap().unwrap().bytes, stored);
        rec.on_exit(Some(0));
        store.flush();
        assert_eq!(store.session(id).unwrap().unwrap().bytes, stored);
    }

    #[test]
    fn prune_only_removes_sessions_that_ended_long_ago() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let day = 86_400_000;
        let ids: Vec<_> = (0..3).map(|_| new_session_id()).collect();
        let mut recs: Vec<_> = ids.iter().map(|id| store.begin_session(*id, &profile(), 80, 24)).collect();
        for rec in &mut recs {
            rec.on_output(b"needle output\r\n");
        }
        recs[0].on_exit(Some(0));
        recs[1].on_exit(Some(0));
        store.set_open_tabs::<()>(&[], &[]).unwrap();
        // All three started ten days ago; 0 ended an hour ago, 1 nine days
        // ago, 2 is still running.
        let conn = rusqlite::Connection::open(store.path()).unwrap();
        let now = now_ms();
        let set = |id: SessionId, ended: Option<i64>| {
            conn.execute(
                "UPDATE sessions SET started_at = ?2, ended_at = ?3 WHERE id = ?1",
                rusqlite::params![id.to_string(), now - 10 * day, ended],
            )
            .unwrap();
        };
        set(ids[0], Some(now - 3_600_000));
        set(ids[1], Some(now - 9 * day));
        set(ids[2], None);

        assert_eq!(store.prune(7).unwrap(), 1);
        assert!(store.session(ids[0]).unwrap().is_some());
        assert!(store.session(ids[1]).unwrap().is_none());
        assert!(store.session(ids[2]).unwrap().is_some());
        let hits = store.search("needle", 10).unwrap();
        assert!(hits.iter().all(|h| h.session != ids[1]), "{hits:?}");
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM search_index WHERE session_id = ?1", [ids[1].to_string()], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0, "FTS rows of pruned sessions are removed");
    }

    #[test]
    fn asciicast_keeps_utf8_split_across_chunks() {
        let (store, _tmp) = HistoryStore::open_temp().unwrap();
        let id = new_session_id();
        let mut rec = store.begin_session(id, &profile(), 80, 24);
        let euro = "€".as_bytes();
        rec.on_output(&[b"price ", &euro[..1]].concat());
        rec.on_output(&euro[1..2]);
        rec.on_output(&[&euro[2..], b" 5"].concat());
        // Export flushes by itself.
        let out = std::env::temp_dir().join(format!("{id}.cast"));
        store.export_asciicast(id, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        let output: String = text
            .lines()
            .skip(1)
            .map(|l| serde_json::from_str::<(f64, String, String)>(l).unwrap())
            .filter(|(_, code, _)| code == "o")
            .map(|(_, _, data)| data)
            .collect();
        assert_eq!(output, "price € 5");
    }
}
