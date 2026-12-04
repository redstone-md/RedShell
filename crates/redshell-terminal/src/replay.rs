//! The screen as a byte stream that redraws it in a fresh terminal.
//!
//! A client that joins a running session (a phone attaching to a server
//! session) needs what is on screen now, not the whole history of bytes. A
//! [`Replay`] holds the recent scrollback and the screen as ANSI text, then
//! the state a program left behind that is invisible in the cells: the
//! cursor position and pen, the input and mouse modes, the cursor style and
//! the title. Feeding it into a terminal of the same size, right after a
//! reset, gives that terminal the same grid and modes; the live output that
//! follows (from [`Replay::offset`] on) then lands exactly as it would have.
//!
//! Known gaps: a scroll region (DECSTBM), saved cursors and character sets
//! are not carried, and while a full-screen program uses the alternate
//! screen only that screen is sent (the normal screen behind it is not
//! reachable through alacritty's API), so it comes back blank once the
//! program exits. Programs redraw on the resize a joining client causes.

use std::fmt::Write as _;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape as VtCursorShape};

use crate::mouse::MouseProtocol;
use crate::snapshot::CursorShape;

/// Terminal state that decides how input is encoded and how the screen is
/// drawn, as carried by a [`Replay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenModes {
    pub alt_screen: bool,
    /// DECCKM: arrows send `ESC O A` instead of `ESC [ A`.
    pub app_cursor: bool,
    /// DECKPAM: the keypad sends application sequences.
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    /// Mouse reporting the program asked for, with its encoding.
    pub mouse: Option<MouseProtocol>,
    /// DECSET 1004: focus in and out are reported.
    pub focus_reporting: bool,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShape,
    pub cursor_blinking: bool,
    pub title: Option<String>,
}

/// The screen and recent scrollback serialized as ANSI, plus the modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replay {
    pub cols: u16,
    pub rows: u16,
    /// Write this into a reset terminal of `cols` × `rows`.
    pub data: String,
    pub modes: ScreenModes,
    /// Output bytes parsed into the grid when this was taken (see
    /// [`crate::Terminal::output_offset`]); live output continues from here.
    pub offset: u64,
}

/// SGR state of a cell: what the pen has to be to draw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pen {
    fg: Color,
    bg: Color,
    flags: Flags,
    underline: Option<Color>,
}

/// Flags that are not drawing attributes.
const LAYOUT_FLAGS: Flags =
    Flags::WRAPLINE.union(Flags::WIDE_CHAR).union(Flags::WIDE_CHAR_SPACER).union(Flags::LEADING_WIDE_CHAR_SPACER);

impl Pen {
    fn of(cell: &Cell) -> Self {
        Self { fg: cell.fg, bg: cell.bg, flags: cell.flags - LAYOUT_FLAGS, underline: cell.underline_color() }
    }

    fn plain() -> Self {
        Self::of(&Cell::default())
    }

    /// `ESC [ 0 ; … m`: resets, then sets every attribute of this pen.
    fn write(&self, out: &mut String) {
        out.push_str("\x1b[0");
        let flags = [
            (Flags::BOLD, "1"),
            (Flags::DIM, "2"),
            (Flags::ITALIC, "3"),
            (Flags::UNDERLINE, "4"),
            (Flags::DOUBLE_UNDERLINE, "4:2"),
            (Flags::UNDERCURL, "4:3"),
            (Flags::DOTTED_UNDERLINE, "4:4"),
            (Flags::DASHED_UNDERLINE, "4:5"),
            (Flags::INVERSE, "7"),
            (Flags::HIDDEN, "8"),
            (Flags::STRIKEOUT, "9"),
        ];
        for (flag, code) in flags {
            if self.flags.contains(flag) {
                out.push(';');
                out.push_str(code);
            }
        }
        write_color(out, self.fg, 30, 90, 38);
        write_color(out, self.bg, 40, 100, 48);
        if let Some(color) = self.underline {
            write_color(out, color, 58, 58, 58);
        }
        out.push('m');
    }
}

/// Appends `;<code>` for `color`: `base + n` for the 8 standard colours,
/// `bright + n` for the bright ones, `extended;5;i` or `extended;2;r;g;b`
/// otherwise. Default colours add nothing.
fn write_color(out: &mut String, color: Color, base: u8, bright: u8, extended: u8) {
    let _ = match color {
        Color::Named(named) => match named as usize {
            n @ 0..=7 if base != extended => write!(out, ";{}", base as usize + n),
            n @ 8..=15 if base != extended => write!(out, ";{}", bright as usize + n - 8),
            n @ 0..=15 => write!(out, ";{extended};5;{n}"),
            _ => Ok(()),
        },
        Color::Indexed(i) => write!(out, ";{extended};5;{i}"),
        Color::Spec(rgb) => write!(out, ";{extended};2;{};{};{}", rgb.r, rgb.g, rgb.b),
    };
}

/// Draws cells while keeping track of the pen, so SGR is written only when
/// the style changes.
struct Painter {
    out: String,
    pen: Pen,
}

impl Painter {
    /// Draws the cell at column `col` (0-based) of the current row.
    fn cell(&mut self, cell: &Cell, col: usize) {
        let pen = Pen::of(cell);
        if pen != self.pen {
            pen.write(&mut self.out);
            self.pen = pen;
        }
        self.out.push(cell.c);
        if cell.c == '\t' {
            // A tab keeps '\t' in its first cell and jumps to the next stop;
            // come back so the cells it skipped are drawn like any other.
            let _ = write!(self.out, "\x1b[{}G", col + 2);
        }
        if let Some(zerowidth) = cell.zerowidth() {
            self.out.extend(zerowidth);
        }
    }

    fn reset_pen(&mut self) {
        if self.pen != Pen::plain() {
            self.out.push_str("\x1b[0m");
            self.pen = Pen::plain();
        }
    }
}

/// Whether a cell is an unstyled blank: trailing ones are not written.
fn is_blank(cell: &Cell) -> bool {
    cell.c == ' ' && Pen::of(cell) == Pen::plain()
}

/// Whether a cell is the right half of a wide glyph, or the gap left where
/// one did not fit; the terminal recreates both when the glyph is written.
fn is_spacer(cell: &Cell) -> bool {
    cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
}

/// Serializes `term` (with at most `scrollback` lines of history) for a
/// fresh terminal of the same size. `title` is the window title, which
/// alacritty keeps private.
pub(crate) fn build_replay<T>(term: &Term<T>, title: Option<&str>, scrollback: usize, offset: u64) -> Replay {
    let grid = term.grid();
    let mode = *term.mode();
    let (cols, rows) = (term.columns(), term.screen_lines());
    let history = grid.history_size().min(scrollback);
    let mut painter = Painter { out: String::from("\x1bc"), pen: Pen::plain() };
    if mode.contains(TermMode::ALT_SCREEN) {
        painter.out.push_str("\x1b[?1049h");
    }

    let total = history + rows;
    for i in 0..total {
        let row = &grid[Line(i as i32 - history as i32)];
        let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let end =
            if wrapped { cols } else { (0..cols).rev().find(|&c| !is_blank(&row[Column(c)])).map_or(0, |c| c + 1) };
        for c in 0..end {
            let cell = &row[Column(c)];
            if !is_spacer(cell) {
                painter.cell(cell, c);
            }
        }
        if i + 1 < total && !wrapped {
            // A newline that scrolls fills the new row with the pen's background.
            painter.reset_pen();
            painter.out.push_str("\r\n");
        }
    }

    restore_cursor(&mut painter, term);
    let out = &mut painter.out;
    write_modes(out, mode);
    let style = term.cursor_style();
    let shape = match style.shape {
        VtCursorShape::Block => CursorShape::Block,
        VtCursorShape::Underline => CursorShape::Underline,
        VtCursorShape::Beam => CursorShape::Bar,
        VtCursorShape::HollowBlock => CursorShape::Hollow,
        VtCursorShape::Hidden => CursorShape::Hidden,
    };
    let decscusr = match shape {
        CursorShape::Underline => Some(3),
        CursorShape::Bar => Some(5),
        CursorShape::Block if style.blinking => Some(1),
        _ => None,
    };
    if let Some(code) = decscusr {
        // Odd codes blink, the even code after each is steady.
        let _ = write!(out, "\x1b[{} q", code + u8::from(!style.blinking && code != 1));
    }
    let title = title.map(|t| t.chars().filter(|c| !c.is_control()).collect::<String>());
    if let Some(title) = &title {
        let _ = write!(out, "\x1b]2;{title}\x07");
    }

    Replay {
        cols: cols as u16,
        rows: rows as u16,
        data: painter.out,
        modes: ScreenModes {
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse: MouseProtocol::from_mode(mode),
            focus_reporting: mode.contains(TermMode::FOCUS_IN_OUT),
            cursor_visible: mode.contains(TermMode::SHOW_CURSOR),
            cursor_shape: shape,
            cursor_blinking: style.blinking,
            title,
        },
        offset,
    }
}

/// Moves the cursor where it is, with a pending wrap when the program left
/// one (the next glyph goes to the next row), and sets the pen it draws with.
fn restore_cursor<T>(painter: &mut Painter, term: &Term<T>) {
    let grid = term.grid();
    let cursor = &grid.cursor;
    let line = cursor.point.line;
    let last = term.columns() - 1;
    painter.reset_pen();
    if cursor.input_needs_wrap {
        // Rewriting the last glyph of the row leaves the terminal waiting to wrap.
        let row = &grid[line];
        let col = if row[Column(last)].flags.contains(Flags::WIDE_CHAR_SPACER) { last - 1 } else { last };
        let _ = write!(painter.out, "\x1b[{};{}H", line.0 + 1, col + 1);
        painter.cell(&row[Column(col)], col);
    } else {
        let _ = write!(painter.out, "\x1b[{};{}H", line.0 + 1, cursor.point.column.0 + 1);
    }
    painter.reset_pen();
    let pen = Pen::of(&cursor.template);
    if pen != Pen::plain() {
        pen.write(&mut painter.out);
    }
}

/// DECSET/DECRST sequences for the modes that differ from a reset terminal.
fn write_modes(out: &mut String, mode: TermMode) {
    let private = [
        (TermMode::APP_CURSOR, 1, true),
        (TermMode::LINE_WRAP, 7, false),
        (TermMode::SHOW_CURSOR, 25, false),
        (TermMode::MOUSE_REPORT_CLICK, 1000, true),
        (TermMode::MOUSE_DRAG, 1002, true),
        (TermMode::MOUSE_MOTION, 1003, true),
        (TermMode::FOCUS_IN_OUT, 1004, true),
        (TermMode::UTF8_MOUSE, 1005, true),
        (TermMode::SGR_MOUSE, 1006, true),
        (TermMode::BRACKETED_PASTE, 2004, true),
    ];
    for (flag, code, off_by_default) in private {
        let on = mode.contains(flag);
        if on == off_by_default {
            let _ = write!(out, "\x1b[?{code}{}", if on { 'h' } else { 'l' });
        }
    }
    if mode.contains(TermMode::INSERT) {
        out.push_str("\x1b[4h");
    }
    if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
        out.push_str("\x1b[20h");
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        out.push_str("\x1b=");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{GridSize, Terminal, TerminalOptions};
    use crate::mouse::{MouseEncoding, MouseTracking};

    fn terminal(cols: u16, rows: u16) -> Terminal {
        Terminal::detached(TerminalOptions {
            size: GridSize { cols, rows, cell_width: 8, cell_height: 16 },
            ..Default::default()
        })
    }

    /// Feeds `bytes` into a terminal, replays it into a fresh one, and checks
    /// both agree; then feeds `after` into both and checks again, which
    /// catches a wrong pen, cursor or pending wrap.
    fn round_trip(cols: u16, rows: u16, bytes: &[u8], after: &[u8]) -> (Terminal, Terminal) {
        let source = terminal(cols, rows);
        source.feed(bytes);
        let replay = source.replay(usize::MAX);
        assert_eq!((replay.cols, replay.rows), (cols, rows));
        let copy = terminal(cols, rows);
        copy.feed(replay.data.as_bytes());
        assert_same(&source, &copy, "after the replay");
        assert_eq!(copy.replay(usize::MAX).modes, replay.modes, "modes survive the replay");
        source.feed(after);
        copy.feed(after);
        assert_same(&source, &copy, "after more output");
        (source, copy)
    }

    fn assert_same(a: &Terminal, b: &Terminal, when: &str) {
        a.with_term(|ta| {
            b.with_term(|tb| {
                let (ga, gb) = (ta.grid(), tb.grid());
                assert_eq!(ga.history_size(), gb.history_size(), "history {when}");
                assert_eq!(ga.cursor.point, gb.cursor.point, "cursor {when}");
                assert_eq!(ga.cursor.input_needs_wrap, gb.cursor.input_needs_wrap, "pending wrap {when}");
                assert_eq!(Pen::of(&ga.cursor.template), Pen::of(&gb.cursor.template), "pen {when}");
                let relevant = TermMode::ANY - TermMode::VI;
                assert_eq!(*ta.mode() & relevant, *tb.mode() & relevant, "modes {when}");
                assert_eq!(ta.cursor_style(), tb.cursor_style(), "cursor style {when}");
                let history = ga.history_size() as i32;
                for line in -history..ta.screen_lines() as i32 {
                    for col in 0..ta.columns() {
                        let (ca, cb) = (&ga[Line(line)][Column(col)], &gb[Line(line)][Column(col)]);
                        let at = format!("cell {line},{col} {when}");
                        assert_eq!(ca.c, cb.c, "{at}");
                        assert_eq!(Pen::of(ca), Pen::of(cb), "{at}");
                        assert_eq!(ca.flags & LAYOUT_FLAGS, cb.flags & LAYOUT_FLAGS, "{at}");
                        assert_eq!(ca.zerowidth(), cb.zerowidth(), "{at}");
                    }
                }
            })
        });
    }

    #[test]
    fn styled_text_scrollback_and_wrapping() {
        let mut bytes = Vec::new();
        for i in 0..12 {
            bytes.extend(format!("\x1b[3{}mline {i}\x1b[0m plain\r\n", i % 8).as_bytes());
        }
        bytes.extend(b"\x1b[1;4:3;38;5;202;48;2;10;20;30mfancy\x1b[0m \x1b[7;9mrev\x1b[0m\r\n");
        bytes.extend("a long line that wraps across rows: 日本語 e\u{301} 0123456789\r\n".as_bytes());
        bytes.extend(b"\x1b[44m   \x1b[0m trailing bg\r\na\tb\r\n\tindented\tx\r\n\x1b[32;1mpen left on ");
        round_trip(20, 6, &bytes, b"more\r\n\r\nand more text that wraps around\r\n");
    }

    #[test]
    fn pending_wrap_and_wide_glyphs_at_the_edge() {
        let (_, copy) = round_trip(10, 4, "0123456789".as_bytes(), b"x");
        assert!(copy.plain_text().contains("0123456789\nx"));
        round_trip(10, 4, "abcdefgh日".as_bytes(), "y".as_bytes());
        round_trip(10, 4, "abcdefghi日z".as_bytes(), b"\r\nnext");
    }

    #[test]
    fn modes_cursor_and_title() {
        let bytes =
            b"\x1b]2;my title\x07\x1b[?1h\x1b=\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?25l\x1b[6 q\x1b[3;4Hx";
        let (source, _) = round_trip(20, 5, bytes, b"\x1b[?25hy");
        source.feed(b"\x1b[?25l");
        let modes = source.replay(0).modes;
        assert_eq!(modes.title.as_deref(), Some("my title"));
        assert!(modes.app_cursor && modes.app_keypad && modes.bracketed_paste && modes.focus_reporting);
        assert_eq!(modes.mouse, Some(MouseProtocol { tracking: MouseTracking::Drag, encoding: MouseEncoding::Sgr }));
        assert!(!modes.cursor_visible);
        assert_eq!((modes.cursor_shape, modes.cursor_blinking), (CursorShape::Bar, false));
    }

    #[test]
    fn alternate_screen() {
        let bytes = b"shell output\r\n$ vim\r\n\x1b[?1049h\x1b[H\x1b[2J\x1b[7m status \x1b[0m\x1b[2;1H~\x1b[3;1H~";
        let (source, copy) = round_trip(20, 5, bytes, b"\x1b[4;1Hedit");
        assert!(source.replay(0).modes.alt_screen);
        // Leaving it shows the normal screen, which the replay could not carry.
        copy.feed(b"\x1b[?1049l");
        assert!(!copy.replay(0).modes.alt_screen);
    }

    #[test]
    fn scrollback_is_capped() {
        let t = terminal(20, 3);
        for i in 0..50 {
            t.feed(format!("row {i}\r\n").as_bytes());
        }
        let copy = terminal(20, 3);
        copy.feed(t.replay(10).data.as_bytes());
        let text = copy.plain_text();
        assert!(text.starts_with("row 38\n"), "{text}");
        assert!(text.ends_with("row 49"));
    }
}
