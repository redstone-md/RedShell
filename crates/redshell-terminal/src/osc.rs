//! Streaming scanner for the OSC sequences RedShell cares about but the VT
//! parser does not surface: OSC 7 and OSC 9;9 (working directory), OSC 133
//! (shell integration prompt/command marks) and the desktop notifications of
//! OSC 9 (iTerm2) and OSC 777 (`notify`, urxvt). Sequences may be split
//! across reads.
//!
//! Each event carries the offset just past its terminator within the fed
//! chunk, so the caller can advance the VT parser exactly up to the mark and
//! read the cursor position at that moment.

/// Shell integration events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    /// OSC 7 `file://host/path`, or OSC 9;9 `path` (Windows Terminal, from
    /// ConEmu), as a path for this platform.
    Cwd(String),
    /// OSC 133;A
    PromptStart,
    /// OSC 133;B – the user starts typing a command.
    CommandStart,
    /// OSC 133;C – the command runs, output follows.
    OutputStart,
    /// OSC 133;D[;code]
    CommandFinished(Option<i32>),
    /// OSC 9;`body` or OSC 777;notify;`title`;`body`: the program asks for
    /// a desktop notification.
    Notify { title: Option<String>, body: String },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

#[derive(Debug, Default)]
pub struct OscScanner {
    state: State,
    buf: Vec<u8>,
}

const MAX_OSC: usize = 4096;

impl OscScanner {
    /// Scans `bytes`, pushing `(end offset, event)` pairs.
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<(usize, OscEvent)>) {
        for (i, &b) in bytes.iter().enumerate() {
            self.state = match (self.state, b) {
                (State::Ground, 0x1b) => State::Escape,
                (State::Ground, _) => State::Ground,
                (State::Escape, b']') => {
                    self.buf.clear();
                    State::Osc
                }
                (State::Escape, 0x1b) => State::Escape,
                (State::Escape, _) => State::Ground,
                (State::Osc, 0x07) => {
                    self.finish(i + 1, out);
                    State::Ground
                }
                (State::Osc, 0x1b) => State::OscEscape,
                (State::Osc, _) => {
                    if self.buf.len() < MAX_OSC {
                        self.buf.push(b);
                        State::Osc
                    } else {
                        State::Ground
                    }
                }
                (State::OscEscape, b'\\') => {
                    self.finish(i + 1, out);
                    State::Ground
                }
                (State::OscEscape, b']') => {
                    self.buf.clear();
                    State::Osc
                }
                (State::OscEscape, _) => State::Ground,
            };
        }
    }

    fn finish(&mut self, end: usize, out: &mut Vec<(usize, OscEvent)>) {
        let Ok(text) = std::str::from_utf8(&self.buf) else { return };
        let event = if let Some(rest) = text.strip_prefix("7;") {
            match PathStyle::native().file_url(rest) {
                Some(path) => OscEvent::Cwd(path),
                None => return,
            }
        } else if let Some(rest) = text.strip_prefix("9;9;") {
            match PathStyle::native().conemu_path(rest) {
                Some(path) => OscEvent::Cwd(path),
                None => return,
            }
        } else if let Some(rest) = text.strip_prefix("777;notify;") {
            let (title, body) = rest.split_once(';').unwrap_or(("", rest));
            OscEvent::Notify { title: (!title.is_empty()).then(|| title.to_owned()), body: body.to_owned() }
        } else if let Some(body) = text.strip_prefix("9;") {
            // ConEmu uses OSC 9;<number>;… for progress, cwd and more.
            let code = body.split(';').next().unwrap_or_default();
            if !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()) {
                return;
            }
            OscEvent::Notify { title: None, body: body.to_owned() }
        } else if let Some(rest) = text.strip_prefix("133;") {
            let mut parts = rest.split(';');
            match parts.next() {
                Some("A") => OscEvent::PromptStart,
                Some("B") => OscEvent::CommandStart,
                Some("C") => OscEvent::OutputStart,
                Some("D") => OscEvent::CommandFinished(parts.next().and_then(|c| c.parse().ok())),
                _ => return,
            }
        } else {
            return;
        };
        out.push((end, event));
    }
}

/// How a reported working directory maps onto a local path.
///
/// Any program can print these sequences (a `cat` of a hostile file, a
/// remote session), and on Windows merely checking a UNC path such as
/// `\\attacker\share` sends the user's NTLM credentials to that host. So
/// Windows paths are only ever local drives or the shares of local WSL
/// distributions.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PathStyle {
    /// The host is ignored: `file://box/home/u` → `/home/u`.
    Unix,
    /// `host` is this computer's name.
    Windows { host: String },
}

/// The UNC hosts of local WSL distributions, the only shares accepted.
const WSL_SHARES: [&str; 2] = [r"\\wsl.localhost\", r"\\wsl$\"];

impl PathStyle {
    fn native() -> Self {
        if cfg!(windows) {
            Self::Windows { host: std::env::var("COMPUTERNAME").unwrap_or_default() }
        } else {
            Self::Unix
        }
    }

    /// OSC 7: `file://host/some%20path` → `/some path`. On Windows, only
    /// this computer's URLs are accepted (`file://pc/C:/x` → `C:\x`, MSYS /
    /// Git Bash `file://pc/c/x` and Cygwin `file://pc/cygdrive/c/x` →
    /// `C:\x`), plus WSL shares (`file://wsl.localhost/Ubuntu/x` →
    /// `\\wsl.localhost\Ubuntu\x`). Paths under the MSYS2 or Cygwin root
    /// (`/home/me`) are rejected: where that root lives is not known here.
    fn file_url(&self, url: &str) -> Option<String> {
        let (host, path) = match url.strip_prefix("file://") {
            Some(rest) => rest.find('/').map_or((rest, "/"), |i| rest.split_at(i)),
            None => ("", url),
        };
        let path = percent_decode(path);
        let Self::Windows { host: this_pc } = self else { return Some(path) };
        let backslashed = |p: &str| p.replace('/', "\\");
        if WSL_SHARES.iter().any(|share| share[2..share.len() - 1].eq_ignore_ascii_case(host)) {
            return self.accept(format!(r"\\{host}{}", backslashed(&path)));
        }
        if !is_this_pc(host, this_pc) {
            return None;
        }
        let path = path.strip_prefix("/cygdrive").filter(|p| p.starts_with('/')).unwrap_or(&path);
        let bytes = path.as_bytes();
        let letter_at = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_alphabetic);
        let segment_ends_at = |i: usize| bytes.get(i).is_none_or(|b| *b == b'/');
        if letter_at(1) && bytes.get(2) == Some(&b':') && segment_ends_at(3) {
            // `/C:/Users` → `C:\Users`.
            self.accept(format!(r"{}\{}", &path[1..3], backslashed(path.get(4..).unwrap_or_default())))
        } else if letter_at(1) && segment_ends_at(2) {
            // `/c/Users` → `C:\Users`.
            self.accept(format!(
                r"{}:\{}",
                path[1..2].to_ascii_uppercase(),
                backslashed(path.get(3..).unwrap_or_default())
            ))
        } else {
            // A rooted path without a drive: nothing local to go to.
            None
        }
    }

    /// OSC 9;9: a native path, possibly in double quotes.
    fn conemu_path(&self, text: &str) -> Option<String> {
        let path = text.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(text);
        self.accept(path.to_owned())
    }

    /// Keeps only absolute paths: on Windows a drive path (`C:\…`) or a WSL
    /// share, never another network path or an NT path such as `\??\UNC\…`.
    fn accept(&self, path: String) -> Option<String> {
        let ok = match self {
            Self::Unix => path.starts_with('/'),
            Self::Windows { .. } => {
                let b = path.as_bytes();
                let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
                let normalized = path.replace('/', "\\");
                drive
                    || WSL_SHARES
                        .iter()
                        .any(|share| normalized.get(..share.len()).is_some_and(|p| p.eq_ignore_ascii_case(share)))
            }
        };
        ok.then_some(path)
    }
}

/// Whether an OSC 7 `host` names this computer, whose NetBIOS name is
/// `this_pc` (`COMPUTERNAME`: at most 15 characters, upper case). Shells
/// such as Git Bash send the DNS host name instead, so its first label is
/// compared, cut to the 15 characters NetBIOS keeps.
fn is_this_pc(host: &str, this_pc: &str) -> bool {
    let label = host.split('.').next().unwrap_or(host);
    let netbios = label.get(..15).unwrap_or(label);
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || (!this_pc.is_empty() && netbios.eq_ignore_ascii_case(this_pc))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_sequences() {
        // A path this platform accepts from OSC 7 (Windows only takes local drives).
        let (url, cwd): (&[u8], &str) =
            if cfg!(windows) { (b"file:///C:/u%20x", r"C:\u x") } else { (b"file://box/home/u%20x", "/home/u x") };
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        s.feed(&[b"hello\x1b]7;", url].concat(), &mut out);
        assert!(out.is_empty());
        s.feed(b"\x07\x1b]133;D;2\x1b\\", &mut out);
        assert_eq!(out, vec![(1, OscEvent::Cwd(cwd.into())), (12, OscEvent::CommandFinished(Some(2)))]);
    }

    #[test]
    fn prompt_marks() {
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        let input = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07";
        s.feed(input, &mut out);
        let events: Vec<_> = out.iter().map(|(_, e)| e.clone()).collect();
        assert_eq!(events, vec![OscEvent::PromptStart, OscEvent::CommandStart, OscEvent::OutputStart]);
        // Offsets point just past each terminator.
        assert_eq!(&input[..out[0].0], b"\x1b]133;A\x07");
        assert_eq!(&input[out[0].0..out[1].0], b"$ \x1b]133;B\x07");
        assert_eq!(out[2].0, input.len());
    }

    fn pc() -> PathStyle {
        PathStyle::Windows { host: "PC".into() }
    }

    fn windows(url: &str) -> Option<String> {
        pc().file_url(url)
    }

    #[test]
    fn unix_urls_ignore_the_host() {
        let unix = PathStyle::Unix;
        assert_eq!(unix.file_url("file://box/home/u%20x").as_deref(), Some("/home/u x"));
        assert_eq!(unix.file_url("file:///tmp").as_deref(), Some("/tmp"));
        assert_eq!(unix.file_url("file://box").as_deref(), Some("/"));
    }

    #[test]
    fn windows_drive_paths() {
        assert_eq!(windows("file://PC/C:/Users/John%20Doe").as_deref(), Some(r"C:\Users\John Doe"));
        assert_eq!(windows("file:///c:/").as_deref(), Some(r"c:\"));
        assert_eq!(windows("file://localhost/D:").as_deref(), Some(r"D:\"));
        assert_eq!(windows("file://pc/C%3A/x").as_deref(), Some(r"C:\x"));
    }

    #[test]
    fn windows_msys_drive_mounts() {
        assert_eq!(windows("file://PC/c/Users/me").as_deref(), Some(r"C:\Users\me"));
        assert_eq!(windows("file://PC/d").as_deref(), Some(r"D:\"));
        assert_eq!(windows("file://PC/cd/x"), None, "only single letters are drives");
        assert_eq!(windows("file://PC/cygdrive/c/Users/me").as_deref(), Some(r"C:\Users\me"));
        assert_eq!(windows("file://PC/cygdrive/d").as_deref(), Some(r"D:\"));
        // The MSYS2 / Cygwin root could be anywhere.
        assert_eq!(windows("file://PC/home/me"), None);
        assert_eq!(windows("file://PC/cygdrive"), None);
    }

    #[test]
    fn windows_matches_dns_names_to_the_computer_name() {
        let long = PathStyle::Windows { host: "DESKTOP-ABCDEFG".into() };
        assert_eq!(windows("file://pc.corp.example.com/c/x").as_deref(), Some(r"C:\x"));
        assert_eq!(long.file_url("file://desktop-abcdefghij/c/x").as_deref(), Some(r"C:\x"));
        assert_eq!(long.file_url("file://desktop-abcdefghij.lan/C:/x").as_deref(), Some(r"C:\x"));
        assert_eq!(long.file_url("file://desktop-abcdef/c/x"), None);
        assert_eq!(PathStyle::Windows { host: String::new() }.file_url("file://.x/c/x"), None);
    }

    #[test]
    fn windows_accepts_wsl_shares() {
        assert_eq!(
            windows("file://wsl.localhost/Ubuntu/home/u%20x").as_deref(),
            Some(r"\\wsl.localhost\Ubuntu\home\u x")
        );
        assert_eq!(windows("file://WSL$/Debian/").as_deref(), Some(r"\\WSL$\Debian\"));
        assert_eq!(pc().conemu_path(r"\\wsl$\Ubuntu\home").as_deref(), Some(r"\\wsl$\Ubuntu\home"));
    }

    /// Checking a UNC path makes Windows authenticate to that host, so
    /// printed text must never point the cwd at a network share.
    #[test]
    fn windows_rejects_network_paths() {
        assert_eq!(windows("file://evil/share/x"), None);
        assert_eq!(windows("file://evil/C:/x"), None);
        assert_eq!(windows("file://PC//evil/share"), None);
        assert_eq!(windows("file://PC/%5C%5Cevil/share"), None);
        assert_eq!(windows("file://PC/%3F%3F/UNC/evil/share"), None);
        assert_eq!(windows("file://wsl.localhost.evil.com/x"), None);
        let rejected =
            [r"\\evil\share", "//evil/share", r"\\?\UNC\evil\share", r"\??\UNC\evil\share", r"\\wsl.localhost.evil\x"];
        for path in rejected {
            assert_eq!(pc().conemu_path(path), None, "{path}");
        }
    }

    #[test]
    fn osc_9_9_paths() {
        assert_eq!(pc().conemu_path(r#""C:\Users\a b""#).as_deref(), Some(r"C:\Users\a b"));
        assert_eq!(pc().conemu_path("D:/x").as_deref(), Some("D:/x"));
        assert_eq!(pc().conemu_path("Users"), None);
        assert_eq!(PathStyle::Unix.conemu_path("/home/u%20x").as_deref(), Some("/home/u%20x"));
        assert_eq!(PathStyle::Unix.conemu_path("relative"), None);
    }

    #[test]
    fn notifications() {
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        s.feed(b"\x1b]9;Build done\x07\x1b]777;notify;Claude;Needs; input\x1b\\\x1b]777;notify;;x\x07", &mut out);
        let events: Vec<_> = out.into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            events,
            vec![
                OscEvent::Notify { title: None, body: "Build done".into() },
                OscEvent::Notify { title: Some("Claude".into()), body: "Needs; input".into() },
                OscEvent::Notify { title: None, body: "x".into() },
            ]
        );
    }

    #[test]
    fn osc_9_9_is_scanned_and_other_9_codes_ignored() {
        let path = if cfg!(windows) { r"C:\x" } else { "/x" };
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        s.feed(format!("\x1b]9;4;1;50\x07\x1b]9;9;\"{path}\"\x1b\\").as_bytes(), &mut out);
        let events: Vec<_> = out.into_iter().map(|(_, e)| e).collect();
        assert_eq!(events, vec![OscEvent::Cwd(path.into())]);
    }
}
