//! Converts the VT grid into a toolkit-agnostic, fully colour-resolved frame.
//!
//! The UI only has to paint rectangles and text segments; all ANSI colour
//! resolution, inverse/dim/hidden handling and selection highlighting lives
//! here, where it can be unit tested without a GPU.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::vte::ansi::{Color, CursorShape as VtCursorShape, NamedColor, Rgb};
use redshell_theme::{Rgba, TerminalPalette};

use crate::search::visible_matches;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Bar,
    Underline,
    Hollow,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorState {
    pub line: usize,
    pub col: usize,
    pub shape: CursorShape,
    /// Cursor sits on a double-width glyph.
    pub wide: bool,
    pub color: Rgba,
    pub text_color: Rgba,
}

/// A run of consecutive cells sharing one style, painted at `col`.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub col: usize,
    /// Width in cells (wide glyphs count 2).
    pub cells: usize,
    pub text: String,
    pub fg: Rgba,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

/// A background rectangle in cell coordinates (`col_end` exclusive).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BgSpan {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub color: Rgba,
}

/// A search match on one viewport line (`col_end` exclusive). The focused
/// match is also the selection; `current` lets the UI outline it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSpan {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    pub lines: Vec<Vec<Segment>>,
    pub backgrounds: Vec<BgSpan>,
    /// Find-in-scrollback matches on screen.
    pub matches: Vec<MatchSpan>,
    pub cursor: Option<CursorState>,
    /// Viewport cell of the cursor even while it is hidden or blinking off
    /// (`None` when scrolled out of view); anchors IME pre-edit text.
    pub cursor_pos: Option<(usize, usize)>,
    pub default_bg: Rgba,
    pub default_fg: Rgba,
    pub display_offset: usize,
    pub history_size: usize,
    pub alt_screen: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SnapshotOptions {
    pub bold_is_bright: bool,
    /// Draw the cursor (the UI clears this during the blink-off phase or when
    /// the view is unfocused, in which case a hollow cursor is drawn).
    pub cursor_visible: bool,
    pub focused: bool,
    /// Preferred shape from settings when the application didn't set one.
    pub default_cursor: CursorShape,
}

/// Resolves VT colours against the theme palette and OSC overrides.
pub struct ColorResolver<'a> {
    palette: &'a TerminalPalette,
    ansi: [Rgba; 16],
    overrides: &'a Colors,
}

impl<'a> ColorResolver<'a> {
    pub fn new(palette: &'a TerminalPalette, overrides: &'a Colors) -> Self {
        Self { palette, ansi: palette.ansi(), overrides }
    }

    fn rgb(c: Rgb) -> Rgba {
        Rgba::new(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0)
    }

    pub fn indexed(&self, idx: u8) -> Rgba {
        if let Some(c) = self.overrides[idx as usize] {
            return Self::rgb(c);
        }
        match idx {
            0..=15 => self.ansi[idx as usize],
            16..=231 => {
                let i = idx - 16;
                let step = |v: u8| if v == 0 { 0.0 } else { (55.0 + v as f32 * 40.0) / 255.0 };
                Rgba::new(step(i / 36), step((i / 6) % 6), step(i % 6), 1.0)
            }
            _ => {
                let v = (8.0 + (idx - 232) as f32 * 10.0) / 255.0;
                Rgba::new(v, v, v, 1.0)
            }
        }
    }

    pub fn named(&self, named: NamedColor) -> Rgba {
        if let Some(c) = self.overrides[named] {
            return Self::rgb(c);
        }
        let idx = named as usize;
        match named {
            NamedColor::Foreground | NamedColor::BrightForeground => self.palette.foreground,
            NamedColor::Background => self.palette.background,
            NamedColor::Cursor => self.palette.cursor,
            NamedColor::DimForeground => self.palette.foreground.mix(self.palette.background, 0.35),
            _ if idx < 16 => self.ansi[idx],
            // Dim variants: DimBlack (259) .. DimWhite (266) map to 0..7 dimmed.
            _ => {
                let base = (idx - NamedColor::DimBlack as usize).min(7);
                self.ansi[base].mix(self.palette.background, 0.35)
            }
        }
    }

    pub fn resolve(&self, color: Color) -> Rgba {
        match color {
            Color::Spec(rgb) => Self::rgb(rgb),
            Color::Indexed(i) => self.indexed(i),
            Color::Named(n) => self.named(n),
        }
    }
}

fn brighten(color: Color) -> Color {
    match color {
        Color::Named(n) if (n as usize) < 8 => Color::Indexed(n as u8 + 8),
        Color::Indexed(i) if i < 8 => Color::Indexed(i + 8),
        other => other,
    }
}

/// Builds a [`Snapshot`] of the visible viewport.
pub fn build_snapshot<T: alacritty_terminal::event::EventListener>(
    term: &Term<T>,
    palette: &TerminalPalette,
    opts: SnapshotOptions,
    search: Option<&mut RegexSearch>,
) -> Snapshot {
    let resolver = ColorResolver::new(palette, term.colors());
    let content = term.renderable_content();
    let cols = term.columns();
    let rows = term.screen_lines();
    let display_offset = content.display_offset;
    let selection = content.selection;
    let default_bg = resolver.named(NamedColor::Background);
    let default_fg = resolver.named(NamedColor::Foreground);

    let mut lines: Vec<Vec<Segment>> = vec![Vec::new(); rows];
    let mut backgrounds: Vec<BgSpan> = Vec::new();

    for indexed in content.display_iter {
        let point = indexed.point;
        let cell = &indexed.cell;
        let viewport_line = (point.line.0 + display_offset as i32) as usize;
        if viewport_line >= rows {
            continue;
        }
        let col = point.column.0;
        let flags = cell.flags;
        if flags.contains(Flags::WIDE_CHAR_SPACER) || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }

        let fg_color = if opts.bold_is_bright && flags.contains(Flags::BOLD) { brighten(cell.fg) } else { cell.fg };
        let mut fg = resolver.resolve(fg_color);
        let mut bg = resolver.resolve(cell.bg);
        let mut bg_is_default = matches!(cell.bg, Color::Named(NamedColor::Background));
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            bg_is_default = false;
        }
        if flags.contains(Flags::DIM) {
            fg = fg.mix(bg, 0.4);
        }
        if flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if selection.is_some_and(|s| s.contains(point)) {
            bg = palette.selection;
            fg = palette.selection_foreground;
            bg_is_default = false;
        }

        let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };

        if !bg_is_default {
            match backgrounds.last_mut() {
                Some(span) if span.line == viewport_line && span.col_end == col && span.color == bg => {
                    span.col_end = col + width;
                }
                _ => backgrounds.push(BgSpan { line: viewport_line, col_start: col, col_end: col + width, color: bg }),
            }
        }

        let ch = cell.c;
        if ch == ' ' || ch == '\0' || ch == '\t' {
            // Blank cells only matter for decorations.
            if !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                continue;
            }
        }
        let bold = flags.contains(Flags::BOLD);
        let italic = flags.contains(Flags::ITALIC);
        let underline = flags.intersects(Flags::ALL_UNDERLINES);
        let strikethrough = flags.contains(Flags::STRIKEOUT);
        let ascii = ch.is_ascii() && width == 1;
        let segs = &mut lines[viewport_line];
        let glyph = if ch == '\0' || ch == '\t' { ' ' } else { ch };

        // Extend the previous segment when the style matches and the cell is
        // adjacent. Non-ASCII glyphs always start their own segment so that
        // font fallback can never shift the grid.
        if ascii
            && let Some(last) = segs.last_mut()
            && last.col + last.cells == col
            && last.fg == fg
            && last.bold == bold
            && last.italic == italic
            && last.underline == underline
            && last.strikethrough == strikethrough
            && last.text.is_ascii()
        {
            last.text.push(glyph);
            last.cells += 1;
            continue;
        }
        let mut text = String::with_capacity(4);
        text.push(glyph);
        if let Some(zw) = cell.zerowidth() {
            text.extend(zw.iter());
        }
        segs.push(Segment { col, cells: width, text, fg, bold, italic, underline, strikethrough });
    }

    let cursor_pos = {
        let p = content.cursor.point;
        let viewport_line = p.line.0 + display_offset as i32;
        (0..rows as i32).contains(&viewport_line).then_some((viewport_line as usize, p.column.0))
    };
    let cursor = {
        let c = content.cursor;
        let viewport_line = c.point.line.0 + display_offset as i32;
        let shape = match c.shape {
            VtCursorShape::Hidden => CursorShape::Hidden,
            _ if !opts.focused => CursorShape::Hollow,
            VtCursorShape::Beam => CursorShape::Bar,
            VtCursorShape::Underline => CursorShape::Underline,
            VtCursorShape::HollowBlock => CursorShape::Hollow,
            VtCursorShape::Block => opts.default_cursor,
        };
        let on_screen = viewport_line >= 0 && (viewport_line as usize) < rows;
        (on_screen && shape != CursorShape::Hidden && (opts.cursor_visible || !opts.focused)).then(|| {
            let cell = &term.grid()[Point::new(Line(c.point.line.0), Column(c.point.column.0))];
            CursorState {
                line: viewport_line as usize,
                col: c.point.column.0,
                shape,
                wide: cell.flags.contains(Flags::WIDE_CHAR),
                color: resolver.named(NamedColor::Cursor),
                text_color: palette.cursor_text,
            }
        })
    };

    let matches = search.map(|regex| match_spans(term, regex)).unwrap_or_default();

    Snapshot {
        cols,
        rows,
        lines,
        backgrounds,
        matches,
        cursor,
        cursor_pos,
        default_bg,
        default_fg,
        display_offset,
        history_size: term.history_size(),
        alt_screen: term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN),
    }
}

/// Splits the visible matches into per-line spans clipped to the viewport.
fn match_spans<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<MatchSpan> {
    let offset = term.grid().display_offset() as i32;
    let rows = term.screen_lines() as i32;
    let cols = term.columns();
    let focused = term.selection.as_ref().and_then(|s| s.to_range(term));
    let mut spans = Vec::new();
    for m in visible_matches(term, regex) {
        let current = focused.is_some_and(|f| f.start == *m.start() && f.end == *m.end());
        let (start, end) = (*m.start(), *m.end());
        for line in start.line.0..=end.line.0 {
            let viewport = line + offset;
            if !(0..rows).contains(&viewport) {
                continue;
            }
            let col_start = if line == start.line.0 { start.column.0 } else { 0 };
            let col_end = if line == end.line.0 { end.column.0 + 1 } else { cols };
            spans.push(MatchSpan { line: viewport as usize, col_start, col_end: col_end.min(cols), current });
        }
    }
    spans
}
