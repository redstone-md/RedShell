//! Child output → VT grid, with shell integration marks applied at the exact
//! byte position they occur.
//!
//! The VT parser is advanced up to each OSC 133 / OSC 7 terminator before the
//! mark is handled, so cursor positions read for a mark are precise even when
//! the prompt, the command and its output arrive in a single read.
//!
//! Prompt positions are recorded *in the grid itself*: cells written right
//! after `OSC 133;A` carry an internal hyperlink id. That way the marks move
//! with scrolling, scrollback rotation and reflow for free, and lookups never
//! go stale.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::vte::ansi::Processor;

use crate::osc::{OscEvent, OscScanner};
use crate::selection_guard::SelectionGuard;

/// Hyperlink id stamped on prompt cells. Never a real link.
pub(crate) const PROMPT_MARK_ID: &str = "redshell:prompt";

/// Shell integration events produced while parsing output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parsed {
    Cwd(String),
    PromptStart,
    /// The text of a submitted command (between OSC 133;B and ;C).
    Command(String),
    CommandFinished(Option<i32>),
    /// A desktop notification (OSC 9 / OSC 777).
    Notify {
        title: Option<String>,
        body: String,
    },
}

#[derive(Default)]
pub(crate) struct OutputParser {
    processor: Processor,
    scanner: OscScanner,
    osc: Vec<(usize, OscEvent)>,
    command_start: Option<Point>,
    /// Template hyperlink to restore while prompt cells are being stamped.
    marking: Option<Option<Hyperlink>>,
    /// Cursor position when the prompt mark arrived.
    mark_origin: Option<Point>,
}

impl OutputParser {
    /// Parses `chunk` into `term`, reporting integration events to `emit`.
    pub fn advance<T: EventListener>(&mut self, term: &mut Term<T>, chunk: &[u8], mut emit: impl FnMut(Parsed)) {
        self.scanner.feed(chunk, &mut self.osc);
        let mut pos = 0;
        let mut events = std::mem::take(&mut self.osc);
        for (end, event) in events.drain(..) {
            self.processor.advance(&mut SelectionGuard(term), &chunk[pos..end]);
            pos = end;
            match event {
                OscEvent::Cwd(cwd) => emit(Parsed::Cwd(cwd)),
                OscEvent::PromptStart => {
                    self.start_marking(term);
                    emit(Parsed::PromptStart);
                }
                OscEvent::CommandStart => {
                    self.stop_marking(term);
                    self.command_start = Some(term.grid().cursor.point);
                }
                OscEvent::OutputStart => {
                    self.stop_marking(term);
                    if let Some(start) = self.command_start.take() {
                        let text = text_between(term, start, term.grid().cursor.point);
                        if !text.is_empty() {
                            emit(Parsed::Command(text));
                        }
                    }
                }
                OscEvent::CommandFinished(code) => {
                    self.stop_marking(term);
                    emit(Parsed::CommandFinished(code));
                }
                OscEvent::Notify { title, body } => emit(Parsed::Notify { title, body }),
            }
        }
        self.osc = events;
        self.processor.advance(&mut SelectionGuard(term), &chunk[pos..]);
        // Shells often print the mark and the prompt in separate writes
        // (bash: PROMPT_COMMAND, then PS1), so stamping carries over a read
        // that printed nothing. Once the prompt is out it stops, so a shell
        // that never sends OSC 133;B cannot mark its whole output.
        if self.mark_origin.is_some_and(|origin| origin != term.grid().cursor.point) {
            self.stop_marking(term);
        }
    }

    fn start_marking<T>(&mut self, term: &mut Term<T>) {
        self.mark_origin = Some(term.grid().cursor.point);
        let template = &mut term.grid_mut().cursor.template;
        if self.marking.is_none() {
            self.marking = Some(template.hyperlink());
        }
        template.set_hyperlink(Some(Hyperlink::new(Some(PROMPT_MARK_ID), String::new())));
    }

    fn stop_marking<T>(&mut self, term: &mut Term<T>) {
        self.mark_origin = None;
        if let Some(previous) = self.marking.take() {
            term.grid_mut().cursor.template.set_hyperlink(previous);
        }
    }
}

pub(crate) fn is_prompt_cell(cell: &Cell) -> bool {
    cell.extra.is_some() && cell.hyperlink().is_some_and(|h| h.id() == PROMPT_MARK_ID)
}

fn line_has_prompt<T>(term: &Term<T>, line: Line) -> bool {
    let row = &term.grid()[line];
    (0..term.columns()).any(|c| is_prompt_cell(&row[Column(c)]))
}

/// Grid lines (negative = scrollback) where a prompt starts, oldest first.
/// Consecutive marked lines (multi-line prompts) count once.
pub(crate) fn prompt_lines<T>(term: &Term<T>) -> Vec<Line> {
    let mut out = Vec::new();
    let mut previous = false;
    let mut line = term.topmost_line();
    while line <= term.bottommost_line() {
        let marked = line_has_prompt(term, line);
        if marked && !previous {
            out.push(line);
        }
        previous = marked;
        line += 1;
    }
    out
}

/// Characters of cells `from..to` on `line`: spacer cells after wide glyphs
/// are skipped and combining characters kept.
pub(crate) fn row_text<T>(term: &Term<T>, line: Line, from: usize, to: usize) -> String {
    let row = &term.grid()[line];
    let mut out = String::new();
    for c in from..to.min(term.columns()) {
        let cell = &row[Column(c)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        out.push(cell.c);
        if let Some(zw) = cell.zerowidth() {
            out.extend(zw);
        }
    }
    out
}

/// Text in the grid from `start` up to `end` (exclusive column on the last
/// line), with trailing blanks of each row removed.
pub(crate) fn text_between<T>(term: &Term<T>, start: Point, end: Point) -> String {
    let mut out = String::new();
    let mut line = start.line;
    while line <= end.line && line <= term.bottommost_line() {
        let from = if line == start.line { start.column.0 } else { 0 };
        let to = if line == end.line && end.column.0 > 0 { end.column.0 } else { term.columns() };
        out.push_str(row_text(term, line, from, to).trim_end());
        line += 1;
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;

    fn term(cols: usize, rows: usize) -> Term<VoidListener> {
        Term::new(Config { scrolling_history: 1000, ..Config::default() }, &TermSize::new(cols, rows), VoidListener)
    }

    fn run(p: &mut OutputParser, t: &mut Term<VoidListener>, bytes: &[u8]) -> Vec<Parsed> {
        let mut out = Vec::new();
        p.advance(t, bytes, |e| out.push(e));
        out
    }

    #[test]
    fn command_captured_within_one_read() {
        let mut t = term(40, 5);
        let mut p = OutputParser::default();
        let events =
            run(&mut p, &mut t, b"\x1b]133;A\x07$ \x1b]133;B\x07echo hi\r\n\x1b]133;C\x07hi\r\n\x1b]133;D;0\x07");
        assert_eq!(
            events,
            vec![Parsed::PromptStart, Parsed::Command("echo hi".into()), Parsed::CommandFinished(Some(0))]
        );
    }

    #[test]
    fn wide_glyphs_have_no_spacers_in_commands() {
        let mut t = term(40, 5);
        let mut p = OutputParser::default();
        let events = run(&mut p, &mut t, "$ \x1b]133;B\x07echo 日本 e\u{301}\r\n\x1b]133;C\x07".as_bytes());
        assert_eq!(events, vec![Parsed::Command("echo 日本 e\u{301}".into())]);
    }

    #[test]
    fn prompt_marks_survive_scrolling() {
        let mut t = term(20, 4);
        let mut p = OutputParser::default();
        for i in 0..6 {
            run(&mut p, &mut t, format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{i}\r\nout{i}\r\n").as_bytes());
        }
        let lines = prompt_lines(&t);
        assert_eq!(lines.len(), 6);
        // Every mark still points at its own prompt after the grid scrolled.
        for (i, line) in lines.iter().enumerate() {
            let text = text_between(&t, Point::new(*line, Column(0)), Point::new(*line, Column(0)));
            assert_eq!(text, format!("$ cmd{i}"));
        }
        // Output and the typed command are not marked.
        assert!(!is_prompt_cell(&t.grid()[lines[0]][Column(2)]));
        assert!(!is_prompt_cell(&t.grid()[Line(lines[0].0 + 1)][Column(0)]));
    }

    #[test]
    fn marking_without_133b_ends_after_the_prompt() {
        let mut t = term(20, 4);
        let mut p = OutputParser::default();
        run(&mut p, &mut t, b"\x1b]133;A\x07> ");
        run(&mut p, &mut t, b"typed\r\nmore output\r\n");
        run(&mut p, &mut t, b"\x1b]133;A\x07");
        run(&mut p, &mut t, b"\x1b[31m$\x1b[0m ");
        run(&mut p, &mut t, b"typed\r\n");
        // The second prompt arrived in a read of its own and is still marked.
        assert_eq!(prompt_lines(&t), vec![Line(0), Line(2)]);
        assert!(!line_has_prompt(&t, Line(1)));
        assert!(!is_prompt_cell(&t.grid()[Line(2)][Column(2)]));
    }

    #[test]
    fn split_sequences_still_parse() {
        let mut t = term(20, 4);
        let mut p = OutputParser::default();
        let mut events: Vec<Parsed> = run(&mut p, &mut t, b"\x1b]133;");
        events.extend(run(&mut p, &mut t, b"A\x07$ "));
        assert_eq!(events, vec![Parsed::PromptStart]);
        assert_eq!(prompt_lines(&t), vec![Line(0)]);
    }
}
