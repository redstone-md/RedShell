//! Hyperlinks under the mouse: explicit OSC 8 links first, then URLs
//! detected in the text of the logical (wrapped) line.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Hyperlink;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

use crate::output::PROMPT_MARK_ID;

/// Schemes recognised in plain text.
const URL_PATTERN: &str = "(https?://|file:|mailto:)[^\\u{0000}-\\u{001F}\\u{007F}-\\u{009F}<>\"\\s{}\\^⟨⟩`|\\\\]+";

/// Characters that end a sentence rather than a URL.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '"'];

/// A link and the cells it covers, in viewport coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub uri: String,
    /// `(line, col_start, col_end)` with `col_end` exclusive.
    pub spans: Vec<(usize, usize, usize)>,
}

pub(crate) fn url_regex() -> RegexSearch {
    RegexSearch::new(URL_PATTERN).expect("valid URL pattern")
}

fn osc8_at<T>(term: &Term<T>, point: Point) -> Option<Hyperlink> {
    term.grid()[point].hyperlink().filter(|h| h.id() != PROMPT_MARK_ID)
}

/// The link covering grid `point`, if any.
pub(crate) fn link_at<T>(term: &Term<T>, point: Point, urls: &mut RegexSearch) -> Option<Link> {
    if let Some(link) = osc8_at(term, point) {
        // Extend over neighbouring cells that carry the same link.
        let (mut start, mut end) = (point, point);
        let first = Point::new(term.topmost_line(), Column(0));
        let last = Point::new(term.bottommost_line(), term.last_column());
        while start > first {
            let prev = start.sub(term, Boundary::Grid, 1);
            if osc8_at(term, prev).as_ref() != Some(&link) {
                break;
            }
            start = prev;
        }
        while end < last {
            let next = end.add(term, Boundary::Grid, 1);
            if osc8_at(term, next).as_ref() != Some(&link) {
                break;
            }
            end = next;
        }
        return Some(Link { uri: link.uri().to_owned(), spans: viewport_spans(term, &(start..=end)) });
    }

    let line_start = term.line_search_left(point);
    let line_end = term.line_search_right(point);
    let found = RegexIter::new(line_start, line_end, Direction::Right, term, urls)
        .find(|m| m.start() <= &point && &point <= m.end())?;
    let mut uri = term.bounds_to_string(*found.start(), *found.end());
    let mut end = *found.end();
    // Drop sentence punctuation and a closing bracket without an opener.
    loop {
        let unbalanced = uri.ends_with(')') && uri.matches(')').count() > uri.matches('(').count();
        if !(uri.ends_with(TRAILING) || unbalanced) {
            break;
        }
        uri.pop();
        end = end.sub(term, Boundary::Grid, 1);
    }
    let range = *found.start()..=end;
    if point > end || uri.ends_with(':') || uri.ends_with("//") {
        return None;
    }
    Some(Link { uri, spans: viewport_spans(term, &range) })
}

fn viewport_spans<T>(term: &Term<T>, range: &Match) -> Vec<(usize, usize, usize)> {
    let offset = term.grid().display_offset() as i32;
    let rows = term.screen_lines() as i32;
    let (start, end) = (*range.start(), *range.end());
    (start.line.0..=end.line.0)
        .filter(|l| (0..rows).contains(&(l + offset)))
        .map(|l| {
            let from = if Line(l) == start.line { start.column.0 } else { 0 };
            let to = if Line(l) == end.line { end.column.0 + 1 } else { term.columns() };
            ((l + offset) as usize, from, to)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn term_with(bytes: &[u8], cols: usize) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &TermSize::new(cols, 4), VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut t, bytes);
        t
    }

    fn at(t: &Term<VoidListener>, line: i32, col: usize) -> Option<Link> {
        link_at(t, Point::new(Line(line), Column(col)), &mut url_regex())
    }

    #[test]
    fn detects_urls_and_trims_punctuation() {
        let t = term_with(b"see https://example.com/a_(b). or (mailto:me@x.org) done", 80);
        let link = at(&t, 0, 10).unwrap();
        assert_eq!(link.uri, "https://example.com/a_(b)");
        assert_eq!(link.spans, vec![(0, 4, 29)]);
        assert_eq!(at(&t, 0, 38).unwrap().uri, "mailto:me@x.org");
        assert_eq!(at(&t, 0, 1), None);
        // The trimmed full stop is not part of the link.
        assert_eq!(at(&t, 0, 29), None);
    }

    #[test]
    fn urls_follow_soft_wraps() {
        let t = term_with(b"xx https://example.com/long/path ok", 20);
        let link = at(&t, 1, 2).unwrap();
        assert_eq!(link.uri, "https://example.com/long/path");
        assert_eq!(link.spans, vec![(0, 3, 20), (1, 0, 12)]);
    }

    #[test]
    fn osc8_links_win_and_prompt_marks_are_ignored() {
        let t = term_with(b"\x1b]8;;https://docs.rs\x07click here\x1b]8;;\x07 http://plain.org", 80);
        let link = at(&t, 0, 3).unwrap();
        assert_eq!(link.uri, "https://docs.rs");
        assert_eq!(link.spans, vec![(0, 0, 10)]);
        assert_eq!(at(&t, 0, 14).unwrap().uri, "http://plain.org");

        let mut t = term_with(b"", 80);
        let mut parser = crate::output::OutputParser::default();
        parser.advance(&mut t, b"\x1b]133;A\x07$ ", |_| {});
        assert_eq!(at(&t, 0, 0), None);
    }
}
