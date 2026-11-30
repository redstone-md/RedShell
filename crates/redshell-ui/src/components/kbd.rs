//! Keyboard shortcut hint, drawn as one small key cap per key.

use gpui::prelude::*;
use gpui::{App, Hsla, SharedString, Window, div, px};

use crate::theme::{ThemeExt, alpha};

#[derive(IntoElement)]
pub struct Kbd {
    keys: SharedString,
    color: Option<Hsla>,
}

impl Kbd {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self { keys: keys.into(), color: None }
    }
    pub fn color(mut self, c: Hsla) -> Self {
        self.color = Some(c);
        self
    }
}

/// Display name of one key of a gpui keystroke. Modifiers are spelled out
/// off macOS, where the symbols are unfamiliar and render small in most UI
/// fonts.
fn key_label(part: &str) -> String {
    let mac = cfg!(target_os = "macos");
    match part {
        "ctrl" => if mac { "⌃" } else { "Ctrl" }.to_owned(),
        "cmd" | "platform" => if mac { "⌘" } else { "Super" }.to_owned(),
        "alt" => if mac { "⌥" } else { "Alt" }.to_owned(),
        "shift" => if mac { "⇧" } else { "Shift" }.to_owned(),
        "enter" => "Enter".to_owned(),
        "escape" => "Esc".to_owned(),
        "space" => "Space".to_owned(),
        "delete" => "Del".to_owned(),
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "tab" => "Tab".to_owned(),
        "pageup" => "PgUp".to_owned(),
        "pagedown" => "PgDn".to_owned(),
        other if other.chars().count() == 1 => other.to_uppercase(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// Splits a keystroke string (`ctrl-k ctrl-t`) into strokes of key labels.
fn strokes(keys: &str) -> Vec<Vec<String>> {
    keys.split_whitespace()
        .map(|stroke| {
            let mut labels: Vec<String> = stroke.split('-').filter(|p| !p.is_empty()).map(key_label).collect();
            // `ctrl--` is ctrl + minus: the trailing dash is the key itself.
            if stroke.ends_with('-') {
                labels.push("-".to_owned());
            }
            labels
        })
        .collect()
}

/// Pretty-prints a gpui keystroke string (`ctrl-shift-t` → `Ctrl+Shift+T`).
pub fn pretty_keys(keys: &str) -> String {
    let sep = if cfg!(target_os = "macos") { "" } else { "+" };
    strokes(keys).into_iter().map(|s| s.join(sep)).collect::<Vec<_>>().join(", ")
}

impl RenderOnce for Kbd {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let color = self.color.unwrap_or_else(|| ui.muted_foreground.into());
        let cap = |label: String| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(18.))
                .min_w(px(18.))
                .px(px(4.))
                .rounded(t.radius_sm())
                .border_1()
                .border_color(ui.border)
                .bg(alpha(ui.muted, 0.7))
                .text_size(t.text_xs())
                .line_height(px(16.))
                .font_family(t.ui_font.clone())
                .text_color(color)
                .child(label)
        };
        div().flex().flex_none().items_center().gap(px(6.)).children(
            strokes(&self.keys)
                .into_iter()
                .map(|stroke| div().flex().items_center().gap(px(2.)).children(stroke.into_iter().map(cap))),
        )
    }
}

/// A row of `key label` pairs for modal footers (`↑ ↓ navigate  Enter select`).
pub fn key_hints<K, L>(hints: impl IntoIterator<Item = (K, L)>, cx: &App) -> gpui::Div
where
    K: Into<SharedString>,
    L: Into<SharedString>,
{
    let t = cx.theme();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.))
        .gap_y(px(6.))
        .text_size(t.text_xs())
        .text_color(t.ui().muted_foreground)
        .children(
            hints
                .into_iter()
                .map(|(keys, label)| div().flex().items_center().gap(px(6.)).child(Kbd::new(keys)).child(label.into())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_strokes_and_spells_keys() {
        assert_eq!(strokes("ctrl-k ctrl-t").len(), 2);
        assert_eq!(strokes("ctrl--"), vec![vec![key_label("ctrl"), "-".to_owned()]]);
        assert_eq!(strokes("alt-enter"), vec![vec![key_label("alt"), "Enter".to_owned()]]);
        if !cfg!(target_os = "macos") {
            assert_eq!(pretty_keys("ctrl-shift-t"), "Ctrl+Shift+T");
            assert_eq!(pretty_keys("ctrl-k ctrl-t"), "Ctrl+K, Ctrl+T");
        }
    }
}
