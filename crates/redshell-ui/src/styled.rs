//! Styling shortcuts shared by components and the app.

use gpui::Styled;

/// Extra fluent styles for any GPUI element.
pub trait StyledExt: Styled + Sized {
    /// One line of text, cut with an ellipsis at the element's width.
    ///
    /// Use this instead of GPUI's `truncate()`: with `whitespace_nowrap` GPUI
    /// 0.2 caches the first, unbounded text measurement and never shortens
    /// the line, so the text is clipped (or spills out) without an ellipsis.
    /// Clamping to one line keeps the measurement width-aware.
    fn truncate_line(self) -> Self {
        self.overflow_hidden().line_clamp(1).text_ellipsis()
    }
}

impl<E: Styled> StyledExt for E {}
