//! ANSI → plain text, used to index output for full-text search.

use vte::{Params, Parser, Perform};

struct Collector<'a> {
    out: &'a mut String,
    /// A carriage return was seen and nothing has been printed since.
    after_cr: &'a mut bool,
}

impl Perform for Collector<'_> {
    fn print(&mut self, c: char) {
        // Text after a bare `\r` overwrites the line (progress bars, spinners);
        // start a new line so the old and new text don't fuse into one word.
        if std::mem::take(self.after_cr) && !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.out.push(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => *self.after_cr = true,
            b'\n' => {
                *self.after_cr = false;
                self.out.push('\n');
            }
            b'\t' => self.out.push('\t'),
            0x08 => {
                self.out.pop();
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, _params: &Params, _i: &[u8], _ignore: bool, action: char) {
        // Cursor-forward is commonly used instead of spaces.
        if action == 'C' {
            self.out.push(' ');
        }
    }
}

/// Stateful stripper (escape sequences may span chunks).
#[derive(Default)]
pub struct AnsiStripper {
    parser: Parser,
    after_cr: bool,
}

impl AnsiStripper {
    pub fn push(&mut self, bytes: &[u8], out: &mut String) {
        let mut collector = Collector { out, after_cr: &mut self.after_cr };
        self.parser.advance(&mut collector, bytes);
    }
}

/// One-shot helper.
pub fn strip_ansi(bytes: &[u8]) -> String {
    let mut out = String::new();
    AnsiStripper::default().push(bytes, &mut out);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn strips() {
        assert_eq!(super::strip_ansi(b"\x1b[1;31mred\x1b[0m\r\nnext\x1b]0;title\x07"), "red\nnext");
    }

    #[test]
    fn bare_carriage_return_separates_overwritten_text() {
        assert_eq!(super::strip_ansi(b"Downloading a\r\x1b[KDownloading b\r\n"), "Downloading a\nDownloading b\n");
        // Split across chunks, and CRLF split between chunks.
        let mut s = super::AnsiStripper::default();
        let mut out = String::new();
        for chunk in [&b"10%\r"[..], b"20%\r", b"\ndone"] {
            s.push(chunk, &mut out);
        }
        assert_eq!(out, "10%\n20%\ndone");
    }
}
