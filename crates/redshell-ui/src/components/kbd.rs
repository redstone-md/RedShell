//! Keyboard shortcut hint.

use gpui::prelude::*;
use gpui::{App, Hsla, SharedString, Window, div, px};

use crate::theme::ThemeExt;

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

/// Pretty-prints a gpui keystroke string (`ctrl-shift-t` → `Ctrl ⇧ T`).
pub fn pretty_keys(keys: &str) -> String {
    keys.split_whitespace()
        .map(|stroke| {
            stroke
                .split('-')
                .map(|part| match part {
                    "ctrl" => "Ctrl".to_owned(),
                    "cmd" | "platform" => "⌘".to_owned(),
                    "alt" => {
                        if cfg!(target_os = "macos") {
                            "⌥".to_owned()
                        } else {
                            "Alt".to_owned()
                        }
                    }
                    "shift" => "⇧".to_owned(),
                    "enter" => "↵".to_owned(),
                    "escape" => "Esc".to_owned(),
                    "space" => "Space".to_owned(),
                    "up" => "↑".to_owned(),
                    "down" => "↓".to_owned(),
                    "left" => "←".to_owned(),
                    "right" => "→".to_owned(),
                    "tab" => "Tab".to_owned(),
                    "pageup" => "PgUp".to_owned(),
                    "pagedown" => "PgDn".to_owned(),
                    other if other.len() == 1 => other.to_uppercase(),
                    other => {
                        let mut c = other.chars();
                        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl RenderOnce for Kbd {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = t.ui();
        div()
            .flex_none()
            .px(px(5.))
            .py(px(1.))
            .rounded(t.radius_sm())
            .border_1()
            .border_color(ui.border)
            .bg(ui.muted)
            .text_size(t.text_xs())
            .font_family(t.mono_font.clone())
            .text_color(self.color.unwrap_or_else(|| ui.muted_foreground.into()))
            .child(pretty_keys(&self.keys))
    }
}
