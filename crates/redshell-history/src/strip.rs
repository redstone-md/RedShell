//! ANSI → plain text, used to index output for full-text search.

use vte::{Params, Parser, Perform};

struct Collector<'a> {
    out: &'a mut String,
}

impl Perform for Collector<'_> {
    fn print(&mut self, c: char) {
        self.out.push(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.out.push('\n'),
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
}

impl AnsiStripper {
    pub fn push(&mut self, bytes: &[u8], out: &mut String) {
        let mut collector = Collector { out };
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
}
