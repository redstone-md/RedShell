//! Editing state of a single-line text field, kept apart from rendering and
//! key handling so it can be tested on its own.
//!
//! Offsets are byte offsets into the text. Carets move by grapheme cluster
//! and by word (Unicode word boundaries), like native text fields.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// Where a caret motion goes, relative to the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
}

/// The text, a selection between a fixed anchor and a moving head (where
/// the caret is drawn), and the pre-edit text of an input method.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineEditor {
    text: String,
    anchor: usize,
    head: usize,
    marked: Option<Range<usize>>,
}

impl LineEditor {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Caret offset: the moving end of the selection.
    pub fn caret(&self) -> usize {
        self.head
    }

    /// The selected range, start before end (empty when nothing is selected).
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// Whether the caret is at the start of the selection.
    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Range of the input method's pre-edit text, if a composition is open.
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// Replaces the whole text and puts the caret at its end.
    pub fn set_text(&mut self, text: &str) {
        self.text = single_line(text);
        self.marked = None;
        self.collapse(self.text.len());
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.head = self.text.len();
    }

    /// Selects the word (or the run of spaces or punctuation) at `offset`.
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        let segments = || self.text.split_word_bound_indices().map(|(start, s)| start..start + s.len());
        let segment = segments().find(|r| offset < r.end).or_else(|| segments().next_back());
        if let Some(r) = segment {
            self.anchor = r.start;
            self.head = r.end;
        }
    }

    /// Moves the caret to `offset`; with `extend` the anchor stays, which
    /// grows or shrinks the selection.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        let offset = self.clamp(offset);
        if extend {
            self.head = offset;
        } else {
            self.collapse(offset);
        }
    }

    /// Moves the caret. Without `extend`, Left/Right on a selection collapse
    /// it to its start or end instead of moving past it.
    pub fn move_caret(&mut self, motion: Motion, extend: bool) {
        let selection = self.selection();
        let target = match motion {
            Motion::Left if !extend && !selection.is_empty() => selection.start,
            Motion::Right if !extend && !selection.is_empty() => selection.end,
            _ => self.target(motion),
        };
        self.move_to(target, extend);
    }

    /// Types `text` over the selection (or the pre-edit text).
    pub fn insert(&mut self, text: &str) {
        let range = self.marked.clone().unwrap_or_else(|| self.selection());
        self.replace(range, text);
    }

    /// Deletes the selection, or when there is none, from the caret to the
    /// motion's target (Backspace is `Left`, Delete is `Right`).
    pub fn delete(&mut self, motion: Motion) {
        let mut range = self.selection();
        if range.is_empty() {
            let target = self.target(motion);
            range = self.head.min(target)..self.head.max(target);
        }
        self.replace(range, "");
    }

    /// Removes the selection and returns it (for Cut).
    pub fn take_selection(&mut self) -> String {
        let taken = self.selected_text().to_owned();
        self.replace(self.selection(), "");
        taken
    }

    /// Replaces `range` with `text` and puts the caret after it; ends any
    /// composition.
    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        let range = self.clamp(range.start)..self.clamp(range.end);
        let text = single_line(text);
        self.text.replace_range(range.clone(), &text);
        self.marked = None;
        self.collapse(range.start + text.len());
    }

    /// Replaces `range` with the input method's pre-edit `text` and marks
    /// it. `selected` is relative to `text`; by default the caret goes after it.
    pub fn replace_and_mark(&mut self, range: Range<usize>, text: &str, selected: Option<Range<usize>>) {
        self.replace(range.clone(), text);
        let start = self.clamp(range.start);
        let len = self.head - start;
        self.marked = (len > 0).then(|| start..start + len);
        if let Some(sel) = selected {
            self.anchor = self.clamp(start + sel.start.min(len));
            self.head = self.clamp(start + sel.end.min(len));
        }
    }

    /// Ends a composition, keeping its text.
    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Byte offset of a UTF-16 offset (the unit platform input methods use).
    pub fn offset_from_utf16(&self, utf16: usize) -> usize {
        utf16_to_byte(&self.text, utf16)
    }

    /// UTF-16 offset of a byte offset.
    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].chars().map(char::len_utf16).sum()
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn collapse(&mut self, offset: usize) {
        self.anchor = offset;
        self.head = offset;
    }

    /// `offset` limited to the text and moved back onto a char boundary.
    fn clamp(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn target(&self, motion: Motion) -> usize {
        let from = self.head;
        match motion {
            Motion::Left => self.text.grapheme_indices(true).map(|(i, _)| i).rev().find(|&i| i < from).unwrap_or(0),
            Motion::Right => {
                self.text.grapheme_indices(true).map(|(i, _)| i).find(|&i| i > from).unwrap_or(self.text.len())
            }
            Motion::WordLeft => self.words().map(|r| r.start).rev().find(|&i| i < from).unwrap_or(0),
            Motion::WordRight => self.words().map(|r| r.end).find(|&i| i > from).unwrap_or(self.text.len()),
            Motion::Home => 0,
            Motion::End => self.text.len(),
        }
    }

    /// Ranges of the words: segments with at least one letter or digit.
    fn words(&self) -> impl DoubleEndedIterator<Item = Range<usize>> + '_ {
        self.text
            .split_word_bound_indices()
            .filter(|(_, s)| s.chars().any(char::is_alphanumeric))
            .map(|(start, s)| start..start + s.len())
    }
}

/// Byte offset in `text` of a UTF-16 offset, clamped to the end.
pub fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    text.len()
}

/// `text` as a single line: line breaks and tabs become spaces, other
/// control characters are dropped.
fn single_line(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\t' => Some(' '),
            '\r' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> LineEditor {
        let mut e = LineEditor::default();
        e.set_text(text);
        e
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut e = editor("hello world");
        e.select_all();
        e.insert("bye");
        assert_eq!(e.text(), "bye");
        assert_eq!(e.caret(), 3);
        assert!(e.selection().is_empty());
    }

    #[test]
    fn shift_motions_extend_from_the_anchor() {
        let mut e = editor("hello world");
        e.move_caret(Motion::WordLeft, true);
        assert_eq!(e.selected_text(), "world");
        assert!(e.is_reversed());
        e.move_caret(Motion::Home, true);
        assert_eq!(e.selected_text(), "hello world");
        e.move_caret(Motion::Right, true);
        assert_eq!(e.selected_text(), "ello world");
    }

    #[test]
    fn plain_arrows_collapse_a_selection_to_its_edge() {
        let mut e = editor("abcdef");
        e.move_to(2, false);
        e.move_to(4, true);
        e.move_caret(Motion::Left, false);
        assert_eq!((e.caret(), e.selection()), (2, 2..2));
        e.move_to(4, true);
        e.move_caret(Motion::Right, false);
        assert_eq!((e.caret(), e.selection()), (4, 4..4));
    }

    #[test]
    fn word_motions_skip_punctuation_and_spaces() {
        let mut e = editor("cd ~/src/red-shell  ");
        e.move_caret(Motion::WordLeft, false);
        assert_eq!(&e.text()[e.caret()..], "shell  ");
        e.move_caret(Motion::WordLeft, false);
        assert_eq!(&e.text()[e.caret()..], "red-shell  ");
        e.move_caret(Motion::Home, false);
        e.move_caret(Motion::WordRight, false);
        assert_eq!(e.caret(), 2);
        e.move_caret(Motion::WordRight, false);
        assert_eq!(&e.text()[..e.caret()], "cd ~/src");
    }

    #[test]
    fn backspace_and_delete_by_grapheme_and_word() {
        let mut e = editor("café 👍🏽");
        e.delete(Motion::Left);
        assert_eq!(e.text(), "café ", "an emoji with a skin tone is one grapheme");
        e.delete(Motion::WordLeft);
        assert_eq!(e.text(), "");

        let mut e = editor("one two three");
        e.move_to(4, false);
        e.delete(Motion::WordRight);
        assert_eq!(e.text(), "one  three");
        e.delete(Motion::Right);
        assert_eq!(e.text(), "one three");
    }

    #[test]
    fn deleting_with_a_selection_removes_only_the_selection() {
        let mut e = editor("one two three");
        e.select_word_at(5);
        assert_eq!(e.selected_text(), "two");
        e.delete(Motion::WordLeft);
        assert_eq!(e.text(), "one  three");
        assert_eq!(e.caret(), 4);
    }

    #[test]
    fn double_click_selects_the_word_or_the_gap() {
        let mut e = editor("git log --oneline");
        e.select_word_at(10);
        assert_eq!(e.selected_text(), "oneline");
        e.select_word_at(3);
        assert_eq!(e.selected_text(), " ");
        e.select_word_at(99);
        assert_eq!(e.selected_text(), "oneline");
    }

    #[test]
    fn cut_takes_the_selection() {
        let mut e = editor("hello world");
        e.select_word_at(0);
        assert_eq!(e.take_selection(), "hello");
        assert_eq!(e.text(), " world");
    }

    #[test]
    fn pasted_line_breaks_become_spaces() {
        let mut e = editor("");
        e.insert("a\r\nb\tc\u{7}");
        assert_eq!(e.text(), "a b c");
    }

    #[test]
    fn offsets_snap_to_char_boundaries() {
        let mut e = editor("éa");
        e.move_to(1, false);
        assert_eq!(e.caret(), 0);
        e.replace(1..99, "x");
        assert_eq!(e.text(), "x");
    }

    #[test]
    fn input_method_composition_replaces_its_marked_text() {
        let mut e = editor("ab");
        e.move_to(1, false);
        e.replace_and_mark(1..1, "に", None);
        assert_eq!(e.marked(), Some(1..4));
        e.replace_and_mark(e.marked().unwrap(), "にほ", Some(0..0));
        assert_eq!((e.text(), e.caret()), ("aにほb", 1));
        e.insert("日本");
        assert_eq!((e.text(), e.caret(), e.marked()), ("a日本b", 7, None));
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let e = editor("a😀b");
        assert_eq!(e.offset_to_utf16(5), 3);
        assert_eq!(e.offset_from_utf16(3), 5);
        assert_eq!(e.range_from_utf16(&(1..3)), 1..5);
        assert_eq!(e.offset_from_utf16(99), 6);
    }
}
