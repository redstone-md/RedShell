//! Find-in-scrollback on top of alacritty's lazy-DFA [`RegexSearch`].
//!
//! The focused match is kept as the grid *selection*: alacritty rotates the
//! selection when output scrolls, so the focus never drifts, and copying
//! right after a search copies the found text.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// What to search for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub case_sensitive: bool,
    /// Treat `text` as a regular expression instead of a literal.
    pub regex: bool,
}

impl SearchQuery {
    pub fn literal(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Default::default() }
    }

    /// The pattern handed to the regex engine.
    fn pattern(&self) -> String {
        let body = if self.regex { self.text.clone() } else { escape(&self.text) };
        if self.case_sensitive { format!("(?-i){body}") } else { format!("(?i){body}") }
    }

    pub(crate) fn compile(&self) -> Result<RegexSearch, String> {
        RegexSearch::new(&self.pattern()).map_err(|e| e.to_string())
    }
}

/// Escapes regex meta characters so `text` matches literally.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Position of the focused match among all matches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchStatus {
    /// 1-based index of the focused match, 0 when nothing matches.
    pub current: usize,
    pub total: usize,
}

/// Where to look relative to the focused match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchDirection {
    /// Towards older output (up).
    Older,
    /// Towards newer output (down).
    Newer,
    /// Keep the focused match when it still matches (query edited),
    /// otherwise the nearest older one.
    Refine,
}

/// The focused match: the current simple selection, when there is one.
fn focused<T>(term: &Term<T>) -> Option<Match> {
    let range = term.selection.as_ref()?.to_range(term)?;
    Some(range.start..=range.end)
}

/// Moves the focus to the next match in `dir` (wrapping around) and scrolls
/// it into view. Returns `None` when nothing matches.
pub(crate) fn step<T: EventListener>(
    term: &mut Term<T>,
    regex: &mut RegexSearch,
    dir: SearchDirection,
) -> Option<Match> {
    let bottom = Point::new(term.bottommost_line(), term.last_column());
    let (origin, direction) = match (focused(term), dir) {
        (None, _) => (bottom, Direction::Left),
        (Some(m), SearchDirection::Older) => (m.start().sub(term, Boundary::Grid, 1), Direction::Left),
        (Some(m), SearchDirection::Newer) => (m.start().add(term, Boundary::Grid, 1), Direction::Right),
        (Some(m), SearchDirection::Refine) => (*m.start(), Direction::Left),
    };
    let found = term.search_next(regex, origin, direction, Side::Left, None)?;
    let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
    selection.update(*found.end(), Side::Right);
    term.selection = Some(selection);
    reveal(term, found.start().line);
    Some(found)
}

/// Scrolls so `line` is visible, centring it when it was off screen.
fn reveal<T: EventListener>(term: &mut Term<T>, line: Line) {
    let offset = term.grid().display_offset() as i32;
    let rows = term.screen_lines() as i32;
    let top = -offset;
    if line >= Line(top) && line < Line(top + rows) {
        return;
    }
    let wanted = (rows / 2 - line.0).clamp(0, term.history_size() as i32);
    term.scroll_display(alacritty_terminal::grid::Scroll::Delta(wanted - offset));
}

/// Every match in the scrollback and screen, oldest first.
pub(crate) fn all_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    RegexIter::new(start, end, Direction::Right, term, regex).collect()
}

pub(crate) fn status<T>(term: &Term<T>, regex: &mut RegexSearch) -> SearchStatus {
    let matches = all_matches(term, regex);
    let current = focused(term).and_then(|f| matches.iter().position(|m| m.start() == f.start())).map_or(0, |i| i + 1);
    SearchStatus { current, total: matches.len() }
}

/// Matches intersecting the viewport (lines `0..rows` at `display_offset`).
pub(crate) fn visible_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let offset = term.grid().display_offset() as i32;
    let top = Line(-offset);
    let bottom = Line(-offset + term.screen_lines() as i32 - 1);
    // Widen to whole logical lines so wrapped matches crossing the edge show.
    let start = term.line_search_left(Point::new(top, Column(0)));
    let end = term.line_search_right(Point::new(bottom, term.last_column()));
    RegexIter::new(start, end, Direction::Right, term, regex).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn term_with(text: &str, rows: usize) -> Term<VoidListener> {
        let mut t =
            Term::new(Config { scrolling_history: 1000, ..Config::default() }, &TermSize::new(30, rows), VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut t, text.as_bytes());
        t
    }

    #[test]
    fn literal_escape_and_case() {
        assert_eq!(SearchQuery::literal("a.b(c)").pattern(), "(?i)a\\.b\\(c\\)");
        let t = term_with("Foo foo FOO f.o\r\n", 3);
        let mut re = SearchQuery::literal("foo").compile().unwrap();
        assert_eq!(all_matches(&t, &mut re).len(), 3);
        let mut re = SearchQuery { text: "foo".into(), case_sensitive: true, regex: false }.compile().unwrap();
        assert_eq!(all_matches(&t, &mut re).len(), 1);
        let mut re = SearchQuery::literal("f.o").compile().unwrap();
        assert_eq!(all_matches(&t, &mut re).len(), 1);
        let mut re = SearchQuery { text: "f.o".into(), case_sensitive: false, regex: true }.compile().unwrap();
        assert_eq!(all_matches(&t, &mut re).len(), 4);
        assert!(SearchQuery { text: "(".into(), case_sensitive: false, regex: true }.compile().is_err());
    }

    #[test]
    fn stepping_wraps_and_scrolls_into_view() {
        let text: String =
            (0..40).map(|i| if i % 10 == 0 { format!("hit {i}\r\n") } else { format!("x{i}\r\n") }).collect();
        let mut t = term_with(&text, 5);
        let mut re = SearchQuery::literal("hit").compile().unwrap();
        // Starts at the newest match and walks up.
        let m = step(&mut t, &mut re, SearchDirection::Older).unwrap();
        assert_eq!(status(&t, &mut re), SearchStatus { current: 4, total: 4 });
        let line = m.start().line.0 + t.grid().display_offset() as i32;
        assert!((0..5).contains(&line), "focused match is on screen");
        step(&mut t, &mut re, SearchDirection::Older).unwrap();
        assert_eq!(status(&t, &mut re).current, 3);
        // Refining keeps the focus while it still matches.
        step(&mut t, &mut re, SearchDirection::Refine).unwrap();
        assert_eq!(status(&t, &mut re).current, 3);
        step(&mut t, &mut re, SearchDirection::Newer).unwrap();
        step(&mut t, &mut re, SearchDirection::Newer).unwrap();
        // Wraps from the newest to the oldest.
        assert_eq!(status(&t, &mut re).current, 1);
        assert_eq!(t.selection_to_string().as_deref(), Some("hit"));
    }

    #[test]
    fn visible_matches_cover_viewport_only() {
        let text: String = (0..40).map(|i| format!("row{i}\r\n")).collect();
        let t = term_with(&text, 5);
        let mut re = SearchQuery::literal("row").compile().unwrap();
        // Viewport: rows 36..39 plus the empty cursor line.
        assert_eq!(visible_matches(&t, &mut re).len(), 4);
    }
}
