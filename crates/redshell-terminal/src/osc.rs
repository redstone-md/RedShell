//! Streaming scanner for the OSC sequences RedShell cares about but the VT
//! parser does not surface: OSC 7 (working directory) and OSC 133 (shell
//! integration prompt/command marks). Sequences may be split across reads.
//!
//! Each event carries the offset just past its terminator within the fed
//! chunk, so the caller can advance the VT parser exactly up to the mark and
//! read the cursor position at that moment.

/// Shell integration events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    /// OSC 7 `file://host/path`.
    Cwd(String),
    /// OSC 133;A
    PromptStart,
    /// OSC 133;B – the user starts typing a command.
    CommandStart,
    /// OSC 133;C – the command runs, output follows.
    OutputStart,
    /// OSC 133;D[;code]
    CommandFinished(Option<i32>),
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
            OscEvent::Cwd(parse_file_url(rest))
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

/// `file://host/some%20path` → `/some path`.
fn parse_file_url(url: &str) -> String {
    let path = url.strip_prefix("file://").map(|rest| rest.find('/').map_or("/", |i| &rest[i..])).unwrap_or(url);
    percent_decode(path)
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
        let mut s = OscScanner::default();
        let mut out = Vec::new();
        s.feed(b"hello\x1b]7;file://box/home/u%20x", &mut out);
        assert!(out.is_empty());
        s.feed(b"\x07\x1b]133;D;2\x1b\\", &mut out);
        assert_eq!(out, vec![(1, OscEvent::Cwd("/home/u x".into())), (12, OscEvent::CommandFinished(Some(2)))]);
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
}
