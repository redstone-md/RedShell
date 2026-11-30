//! The active theme as a GPUI global, plus typography/metrics derived from
//! settings. Components read everything from here, never from constants.

use gpui::{App, BoxShadow, Global, Hsla, Pixels, SharedString, point, px};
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

    /// Scrim behind modals: strong enough that terminal text behind an
    /// overlay recedes instead of competing with it.
    pub fn backdrop(&self) -> Hsla {
        let base =
            if self.theme.is_dark() { Rgba::new(0.0, 0.0, 0.0, 0.72) } else { Rgba::new(0.04, 0.04, 0.07, 0.45) };
        base.into()
    }

    /// Subtle hover fill for ghost surfaces.
    pub fn hover(&self) -> Hsla {
        self.ui().accent.into()
    }

    /// shadcn-style focus ring (`ring-[3px] ring-ring/50`), drawn outside
    /// the element so it never shifts layout.
    pub fn focus_ring(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: alpha(self.ui().ring, 0.35),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(3.),
        }]
    }
}

/// Spacing scale shared by components (multiples of 4 px, like Tailwind).
pub mod space {
    use gpui::{Pixels, px};

    /// 2 px: hairline gaps (segmented options, icon groups).
    pub const HALF: Pixels = px(2.);
    /// 4 px.
    pub const S1: Pixels = px(4.);
    /// 6 px: gap between an icon and its label.
    pub const S1_5: Pixels = px(6.);
    /// 8 px.
    pub const S2: Pixels = px(8.);
    /// 10 px: horizontal padding of list rows.
    pub const S2_5: Pixels = px(10.);
    /// 12 px.
    pub const S3: Pixels = px(12.);
    /// 16 px.
    pub const S4: Pixels = px(16.);
    /// 24 px: modal content inset.
    pub const S6: Pixels = px(24.);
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
