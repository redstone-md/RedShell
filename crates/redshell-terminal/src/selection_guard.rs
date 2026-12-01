//! Keeps the user's selection while a program repaints the screen.
//!
//! alacritty drops the selection whenever an erase (`EL`, `ED`) touches a
//! selected row. Full-screen programs such as Codex (ratatui) and Claude Code
//! (Ink) erase and rewrite rows on every frame, so a selection made in them
//! vanished within milliseconds. Like Windows Terminal, RedShell keeps the
//! selection on the same cells instead; copying returns what is shown there
//! at copy time. Scrolling still moves (or drops) it as before, and so do
//! switching screens, a reset and clearing the main screen into history.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode, Rgb, ScpCharPath, ScpUpdateMode,
    StandardCharset, TabulationClearMode,
};

/// A [`Handler`] that forwards everything to the wrapped [`Term`] but keeps
/// the selection across erases. Pass it to the VT parser in place of the term.
pub(crate) struct SelectionGuard<'a, T>(pub &'a mut Term<T>);

impl<T: EventListener> SelectionGuard<'_, T> {
    /// Runs an erase with the selection set aside, then puts it back.
    fn keeping_selection(&mut self, erase: impl FnOnce(&mut Term<T>)) {
        let selection = self.0.selection.take();
        erase(self.0);
        self.0.selection = selection;
    }
}

/// Forwards trait methods to the wrapped term unchanged.
macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(
            #[inline]
            fn $name(&mut self, $($arg: $ty),*) {
                self.0.$name($($arg),*)
            }
        )*
    };
}

// Every method is spelled out so a parser upgrade that adds one fails clippy
// instead of silently dropping the sequence.
#[deny(clippy::missing_trait_methods)]
impl<T: EventListener> Handler for SelectionGuard<'_, T> {
    fn clear_line(&mut self, mode: LineClearMode) {
        self.keeping_selection(|term| term.clear_line(mode));
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        let repaint = match mode {
            ClearMode::Above | ClearMode::Below => true,
            // On the main screen `ED 2` scrolls the text into the history,
            // where the selection no longer points at it.
            ClearMode::All => self.0.mode().contains(TermMode::ALT_SCREEN),
            ClearMode::Saved => false,
        };
        if repaint {
            self.keeping_selection(|term| term.clear_screen(mode));
        } else {
            self.0.clear_screen(mode);
        }
    }

    forward! {
        set_title(title: Option<String>);
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        input(c: char);
        goto(line: i32, col: usize);
        goto_line(line: i32);
        goto_col(col: usize);
        insert_blank(count: usize);
        move_up(rows: usize);
        move_down(rows: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(arg: usize);
        move_forward(cols: usize);
        move_backward(cols: usize);
        move_down_and_cr(rows: usize);
        move_up_and_cr(rows: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        linefeed();
        bell();
        substitute();
        newline();
        set_horizontal_tabstop();
        scroll_up(lines: usize);
        scroll_down(lines: usize);
        insert_blank_lines(lines: usize);
        delete_lines(lines: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reset_state();
        reverse_index();
        terminal_attribute(attr: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
        report_private_mode(mode: PrivateMode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        reset_color(index: usize);
        clipboard_store(clipboard: u8, base64: &[u8]);
        clipboard_load(clipboard: u8, terminator: &str);
        decaln();
        push_title();
        pop_title();
        text_area_size_pixels();
        text_area_size_chars();
        set_hyperlink(link: Option<Hyperlink>);
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        push_keyboard_mode(mode: KeyboardModes);
        pop_keyboard_modes(to_pop: u16);
        set_keyboard_mode(mode: KeyboardModes, behavior: KeyboardModesApplyBehavior);
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(char_path: ScpCharPath, update_mode: ScpUpdateMode);
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::{GridSize, Terminal, TerminalOptions};

    /// A 20×5 terminal with rows 0 and 1 selected from column 0 to `to_col`.
    fn selected(setup: &[u8], to_col: usize) -> Terminal {
        let size = GridSize { cols: 20, rows: 5, cell_width: 8, cell_height: 16 };
        let t = Terminal::detached(TerminalOptions { size, ..Default::default() });
        t.feed(setup);
        t.start_selection(0, 0, false, 1);
        t.update_selection(1, to_col, true);
        t
    }

    #[test]
    fn survives_tui_redraws() {
        let t = selected(b"\x1b[?1049h\x1b[1;1Hfirst line\x1b[2;1Hsecond line\x1b[5;1HWorking 1s", 5);
        // Codex (ratatui) repaints changed rows with erase-to-end-of-line
        // inside a synchronized update.
        t.feed(b"\x1b[?2026h\x1b[1;11H\x1b[0m\x1b[K\x1b[2;12H\x1b[K\x1b[5;9H2s\x1b[K\x1b[?2026l");
        assert_eq!(t.selection_text().as_deref(), Some("first line\nsecond"));
        // Ink erases whole rows and rewrites them: the selection stays on
        // the same cells and copies what they show now.
        t.feed(b"\x1b[1;1H\x1b[2Kfresh line\x1b[2;1H\x1b[2Kthird line\x1b[J");
        assert_eq!(t.selection_text().as_deref(), Some("fresh line\nthird"));
        t.feed(b"\x1b[2J\x1b[Hnew top\r\nnew second");
        assert_eq!(t.selection_text().as_deref(), Some("new top\nnew se"));
    }

    #[test]
    fn scrolling_still_moves_the_selection() {
        let t = selected(b"one\r\ntwo\r\nthree", 2);
        // A selected row is repainted, then two lines scroll off the top.
        t.feed(b"\x1b[2;1H\x1b[2Ktwo\x1b[5;1H\r\nsix\r\nseven");
        assert_eq!(t.selection_text().as_deref(), Some("one\ntwo"));
    }

    #[test]
    fn leaving_the_screen_drops_the_selection() {
        let dropped = |bytes: &[u8]| {
            let t = selected(b"one\r\ntwo", 2);
            t.feed(bytes);
            t.selection_text().is_none()
        };
        assert!(dropped(b"\x1b[?1049h"), "screen switch");
        assert!(dropped(b"\x1bc"), "reset");
        assert!(dropped(b"\x1b[2J"), "clear on the main screen");
    }
}
