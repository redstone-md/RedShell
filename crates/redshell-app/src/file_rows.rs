//! How a folder listing is ordered and worded: folders first, sorted by
//! a column, names that don't clash, and times and permissions as people
//! read them.

use std::time::SystemTime;

use redshell_remote::sftp::Entry;

/// The column a listing is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
}

/// How a listing is ordered; folders always come first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub ascending: bool,
}

impl Sort {
    /// Sorting by `key` again flips the order; a new column starts
    /// ascending by name, newest or largest first otherwise.
    pub fn toggled(self, key: SortKey) -> Self {
        if self.key == key {
            Self { key, ascending: !self.ascending }
        } else {
            Self { key, ascending: key == SortKey::Name }
        }
    }
}

/// The entries a listing shows, in order: dot files only with `hidden`.
pub fn arrange(entries: &[Entry], sort: Sort, hidden: bool) -> Vec<Entry> {
    let mut rows: Vec<Entry> = entries.iter().filter(|e| hidden || !e.is_hidden()).cloned().collect();
    rows.sort_by(|a, b| {
        let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name));
        let order = match sort.key {
            // Folders have no size of their own: they stay in name order.
            SortKey::Size if a.is_dir() && b.is_dir() => return by_name(),
            SortKey::Name => by_name(),
            SortKey::Size => a.size.cmp(&b.size).then_with(by_name),
            SortKey::Modified => a.modified.cmp(&b.modified).then_with(by_name),
        };
        let order = if sort.ascending { order } else { order.reverse() };
        b.is_dir().cmp(&a.is_dir()).then(order)
    });
    rows
}

/// `name`, or `name (1)`, `name (2)`… (before its extension) when `taken`.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    (1..).map(|n| format!("{stem} ({n}){ext}")).find(|candidate| !taken(candidate)).unwrap_or_default()
}

/// When a file changed, as people say it: `just now`, `5 min ago`, `3 h
/// ago`, `yesterday`, `4 days ago`, then the date.
pub fn relative_time(time: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(time).map(|d| d.as_secs()).unwrap_or(0);
    match secs {
        0..60 => "just now".into(),
        60..3_600 => format!("{} min ago", secs / 60),
        3_600..86_400 => format!("{} h ago", secs / 3_600),
        86_400..172_800 => "yesterday".into(),
        172_800..604_800 => format!("{} days ago", secs / 86_400),
        _ => {
            let date = chrono::DateTime::<chrono::Local>::from(time);
            let this_year = chrono::DateTime::<chrono::Local>::from(now).format("%Y").to_string();
            if date.format("%Y").to_string() == this_year {
                date.format("%b %-d").to_string()
            } else {
                date.format("%b %-d, %Y").to_string()
            }
        }
    }
}

/// `rwxr-xr-x` for the permission bits `mode`.
pub fn permission_string(mode: u32) -> String {
    (0..9).rev().map(|bit| if mode & (1 << bit) == 0 { '-' } else { b"xwr"[bit % 3] as char }).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use redshell_remote::sftp::EntryKind;

    use super::*;

    fn entry(name: &str, kind: EntryKind, size: u64, age_secs: u64) -> Entry {
        Entry {
            name: name.into(),
            path: format!("/x/{name}"),
            kind,
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_secs)),
            permissions: None,
            link_target: None,
        }
    }

    fn names(rows: &[Entry]) -> Vec<&str> {
        rows.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn folders_come_first_in_any_order() {
        let entries = [
            entry("b.txt", EntryKind::File, 10, 50),
            entry("A.log", EntryKind::File, 300, 10),
            entry("src", EntryKind::Dir, 0, 5),
            entry(".env", EntryKind::File, 1, 1),
            entry("link", EntryKind::Link { to_dir: true }, 0, 70),
        ];
        let by = |key, ascending, hidden| arrange(&entries, Sort { key, ascending }, hidden);
        assert_eq!(names(&by(SortKey::Name, true, false)), ["link", "src", "A.log", "b.txt"]);
        assert_eq!(names(&by(SortKey::Name, false, true)), ["src", "link", "b.txt", "A.log", ".env"]);
        assert_eq!(names(&by(SortKey::Size, false, false)), ["link", "src", "A.log", "b.txt"]);
        assert_eq!(names(&by(SortKey::Modified, false, false)), ["src", "link", "A.log", "b.txt"]);
    }

    #[test]
    fn sorting_a_column_again_flips_it() {
        let name = Sort { key: SortKey::Name, ascending: true };
        assert_eq!(name.toggled(SortKey::Name), Sort { key: SortKey::Name, ascending: false });
        assert_eq!(name.toggled(SortKey::Size), Sort { key: SortKey::Size, ascending: false });
    }

    #[test]
    fn free_names_keep_the_extension() {
        let taken = ["a.txt", "a (1).txt", "dir", ".bashrc"];
        let free = |name| free_name(name, |n| taken.contains(&n));
        assert_eq!(free("new.txt"), "new.txt");
        assert_eq!(free("a.txt"), "a (2).txt");
        assert_eq!(free("dir"), "dir (1)");
        assert_eq!(free(".bashrc"), ".bashrc (1)");
    }

    #[test]
    fn times_read_as_people_say_them() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let ago = |secs| relative_time(now - Duration::from_secs(secs), now);
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(300), "5 min ago");
        assert_eq!(ago(3 * 3_600), "3 h ago");
        assert_eq!(ago(30 * 3_600), "yesterday");
        assert_eq!(ago(4 * 86_400), "4 days ago");
        assert!(ago(400 * 86_400).contains(", 20"), "{}", ago(400 * 86_400));
        assert_eq!(relative_time(now + Duration::from_secs(60), now), "just now");
    }

    #[test]
    fn permissions_read_like_ls() {
        assert_eq!(permission_string(0o755), "rwxr-xr-x");
        assert_eq!(permission_string(0o640), "rw-r-----");
    }
}
