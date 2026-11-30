//! The active theme as a GPUI global, plus typography/metrics derived from
//! settings. Components read everything from here, never from constants.

use gpui::{App, Global, Hsla, Pixels, SharedString, px};
use redshell_core::settings::AppearanceSettings;
use redshell_theme::{Rgba, Theme, UiPalette};

/// Theme + appearance settings, resolved for rendering.
#[derive(Clone)]
pub struct ActiveTheme {
    pub theme: Theme,
    pub radius: Pixels,
    pub ui_font: SharedString,
    pub ui_size: Pixels,
    pub mono_font: SharedString,
}

impl Global for ActiveTheme {}

impl ActiveTheme {
    pub fn new(theme: Theme, appearance: &AppearanceSettings) -> Self {
        let radius = px(appearance.radius.unwrap_or(theme.radius));
        let ui_font = theme.font_sans.clone().unwrap_or_else(|| appearance.ui_font_family.clone());
        let mono_font = appearance.font_family.clone();
        Self {
            radius,
            ui_font: ui_font.into(),
            ui_size: px(appearance.ui_font_size),
            mono_font: mono_font.into(),
            theme,
        }
    }

    pub fn ui(&self) -> &UiPalette {
        &self.theme.ui
    }

    /// Radius scale mirroring shadcn (`--radius` ± 2/4 px).
    pub fn radius_sm(&self) -> Pixels {
        (self.radius - px(4.)).max(px(2.))
    }
    pub fn radius_md(&self) -> Pixels {
        (self.radius - px(2.)).max(px(2.))
    }
    pub fn radius_lg(&self) -> Pixels {
        self.radius
    }
    pub fn radius_xl(&self) -> Pixels {
        self.radius + px(4.)
    }

    pub fn text_sm(&self) -> Pixels {
        self.ui_size - px(1.)
    }
    pub fn text_xs(&self) -> Pixels {
        self.ui_size - px(2.)
    }

    /// Overlay used behind modals.
    pub fn backdrop(&self) -> Hsla {
        let base =
            if self.theme.is_dark() { Rgba::new(0.0, 0.0, 0.0, 0.55) } else { Rgba::new(0.05, 0.05, 0.08, 0.35) };
        base.into()
    }

    /// Subtle hover fill for ghost surfaces.
    pub fn hover(&self) -> Hsla {
        self.ui().accent.into()
    }
}

/// `cx.theme()` shorthand.
pub trait ThemeExt {
    fn theme(&self) -> &ActiveTheme;
}

impl ThemeExt for App {
    fn theme(&self) -> &ActiveTheme {
        self.global::<ActiveTheme>()
    }
}

/// Converts a theme colour with an alpha multiplier.
pub fn alpha(c: Rgba, a: f32) -> Hsla {
    c.with_alpha(c.a * a).into()
}
