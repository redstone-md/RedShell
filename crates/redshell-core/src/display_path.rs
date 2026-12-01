//! How paths are shown in the UI: the home directory as `~`, and paths too
//! long for a label cut down to their last components.
//!
//! Paths are handled as text, split on `/` and `\`, so a Windows path is
//! understood (and tested) on any platform.

use std::borrow::Cow;
use std::sync::OnceLock;

const SEPARATORS: [char; 2] = ['/', '\\'];

/// Shows paths relative to a home directory.
#[derive(Debug, Clone, Default)]
pub struct PathDisplay {
    home: Option<String>,
}

impl PathDisplay {
    /// Shows paths under `home` as `~…`; with `None` paths stay as they are.
    pub fn new(home: Option<&str>) -> Self {
        let home = home.map(|h| h.trim_end_matches(SEPARATORS)).filter(|h| !h.is_empty());
        Self { home: home.map(str::to_owned) }
    }

    /// Paths shown relative to the user's home directory.
    pub fn user() -> &'static Self {
        static USER: OnceLock<PathDisplay> = OnceLock::new();
        USER.get_or_init(|| Self::new(dirs::home_dir().as_deref().and_then(std::path::Path::to_str)))
    }

    /// `path` with a leading home directory replaced by `~`, matching whole
    /// components (`/home/al` is not a prefix of `/home/alice`). A Windows
    /// home (with a drive or `\`) matches case-insensitively and with either
    /// separator. The rest of the path keeps its own separators, and text
    /// that is not under the home directory (including `~/…`) is returned
    /// unchanged.
    pub fn tilde<'a>(&self, path: &'a str) -> Cow<'a, str> {
        match self.home.as_deref().and_then(|home| below(path, home)) {
            Some(rest) => Cow::Owned(format!("~{rest}")),
            None => Cow::Borrowed(path),
        }
    }

    /// The label for `text`, at most about `max_chars` long: a path gets the
    /// home directory as `~` and, when still too long, only its last
    /// components (`…/deep/folder`), the part that tells paths apart. Other
    /// text is returned unchanged.
    pub fn compact(&self, text: &str, max_chars: usize) -> String {
        if is_path(text) { tail(&self.tilde(text), max_chars) } else { text.to_owned() }
    }
}

/// What follows `home` in `path` (empty or starting with a separator), when
/// `path` lies under `home`.
fn below<'a>(path: &'a str, home: &str) -> Option<&'a str> {
    let windows = home.contains(['\\', ':']);
    let separators: &[char] = if windows { &SEPARATORS } else { &['/'] };
    let same = |a: &str, b: &str| if windows { a.to_lowercase() == b.to_lowercase() } else { a == b };
    let mut rest = path;
    let mut parts = home.split(separators).peekable();
    while let Some(part) = parts.next() {
        let end = rest.find(separators).unwrap_or(rest.len());
        if !same(&rest[..end], part) {
            return None;
        }
        rest = &rest[end..];
        if parts.peek().is_some() {
            rest = rest.strip_prefix(separators)?;
        }
    }
    Some(rest)
}

/// `/…`, `~…`, `\\server\…` or a drive path such as `C:\…`.
fn is_path(s: &str) -> bool {
    let mut chars = s.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(first), ..) if first == '~' || SEPARATORS.contains(&first) => true,
        (Some(drive), Some(':'), next) => drive.is_ascii_alphabetic() && next.is_none_or(|c| SEPARATORS.contains(&c)),
        _ => false,
    }
}

/// `path` cut to `…` and as many trailing components as fit in `max`
/// characters. The last component is kept whole even when it alone is
/// longer; the UI truncates that end itself.
fn tail(path: &str, max: usize) -> String {
    let len = path.chars().count();
    if len <= max {
        return path.to_owned();
    }
    let trimmed = path.trim_end_matches(SEPARATORS);
    let mut tail: Option<&str> = None;
    for (at, _) in trimmed.rmatch_indices(SEPARATORS) {
        let candidate = &trimmed[at..];
        if tail.is_some() && candidate.chars().count() + 1 > max {
            break;
        }
        tail = Some(candidate);
    }
    match tail {
        Some(tail) if tail.chars().count() + 1 < len => format!("…{tail}"),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: usize = 24;

    fn tilde(path: &str, home: &str) -> String {
        PathDisplay::new(Some(home)).tilde(path).into_owned()
    }

    #[test]
    fn home_becomes_a_tilde() {
        assert_eq!(tilde("/home/me/src", "/home/me"), "~/src");
        assert_eq!(tilde("/home/me", "/home/me/"), "~");
        assert_eq!(tilde("/home/meow/src", "/home/me"), "/home/meow/src");
        assert_eq!(tilde("/home/ME/src", "/home/me"), "/home/ME/src");
        assert_eq!(tilde("/etc", "/home/me"), "/etc");
        assert_eq!(tilde("~/src", "/home/me"), "~/src", "already shortened");
        assert_eq!(PathDisplay::new(None).tilde("/home/me/src"), "/home/me/src");
        assert_eq!(PathDisplay::new(Some("/")).tilde("/etc"), "/etc", "a root home shortens nothing");
    }

    #[test]
    fn windows_home_ignores_case_and_separator_style() {
        let home = r"C:\Users\me";
        assert_eq!(tilde(r"C:\Users\Me\projects", home), r"~\projects");
        assert_eq!(tilde("c:/users/me/projects", home), "~/projects");
        assert_eq!(tilde(r"D:\Users\me\projects", home), r"D:\Users\me\projects");
        assert_eq!(tilde(r"C:\Users\ÉMILE\x", r"C:\Users\émile"), r"~\x", "non-ASCII names too");
    }

    #[test]
    fn other_text_is_kept() {
        let display = PathDisplay::new(Some("/home/me"));
        for title in ["bash", "vim notes.txt", "Windows PowerShell", "user@host: ~/src", ""] {
            assert_eq!(display.compact(title, MAX), title);
        }
    }

    #[test]
    fn long_paths_keep_their_last_components() {
        let none = PathDisplay::new(None);
        let path = "/tmp/rs-long/a-very-long-directory-name/another-quite-long-directory/and-more";
        assert_eq!(none.compact(path, MAX), "…/and-more");
        assert_eq!(none.compact(r"C:\Users\me\projects\very\deep\folder", MAX), r"…\very\deep\folder");
        let windows = PathDisplay::new(Some(r"C:\Users\me"));
        assert_eq!(windows.compact(r"C:\Users\me\projects\very\deep\folder", MAX), r"…\very\deep\folder");
        assert_eq!(none.compact("~/src/redshell/crates/redshell-app/src/", MAX), "…/redshell-app/src");
        assert_eq!(PathDisplay::new(Some("/home/me")).compact("/home/me/src", MAX), "~/src");
    }

    #[test]
    fn an_overlong_last_component_is_kept_whole() {
        let none = PathDisplay::new(None);
        assert_eq!(none.compact("/srv/an-extremely-long-directory-name", MAX), "…/an-extremely-long-directory-name");
        assert_eq!(none.compact("/an-extremely-long-directory-name", MAX), "/an-extremely-long-directory-name");
        assert_eq!(none.compact(r"C:\an-extremely-long-directory-name", MAX), r"…\an-extremely-long-directory-name");
    }

    #[test]
    fn recognises_paths() {
        assert!(is_path("/") && is_path("~") && is_path(r"\\server\share") && is_path("C:") && is_path("d:/x"));
        assert!(!is_path("bash") && !is_path("C:x") && !is_path("1:/x") && !is_path(""));
    }
}
