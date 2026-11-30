//! Theme model.
//!
//! The UI palette mirrors shadcn/ui design tokens one-to-one (the same names
//! tweakcn exports), so any tweakcn theme drops straight in. The terminal
//! palette adds the 16 ANSI colours plus cursor and selection.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::color::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    Light,
    #[default]
    Dark,
}

/// Declares a palette struct whose fields are addressable by their CSS token
/// name, so the CSS importer, TOML loader and defaults share one field list.
macro_rules! token_struct {
    ($(#[$meta:meta])* $name:ident { $($field:ident => $css:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name {
            $(#[serde(rename = $css)] pub $field: Rgba,)*
        }

        impl $name {
            /// Every token name this struct understands.
            pub const TOKENS: &'static [&'static str] = &[$($css),*];

            /// Sets a token by its CSS name; returns `false` for unknown names.
            pub fn set(&mut self, token: &str, value: Rgba) -> bool {
                match token {
                    $($css => { self.$field = value; true })*
                    _ => false,
                }
            }

            pub fn get(&self, token: &str) -> Option<Rgba> {
                match token {
                    $($css => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

token_struct! {
    /// shadcn/ui semantic tokens.
    UiPalette {
        background => "background",
        foreground => "foreground",
        card => "card",
        card_foreground => "card-foreground",
        popover => "popover",
        popover_foreground => "popover-foreground",
        primary => "primary",
        primary_foreground => "primary-foreground",
        secondary => "secondary",
        secondary_foreground => "secondary-foreground",
        muted => "muted",
        muted_foreground => "muted-foreground",
        accent => "accent",
        accent_foreground => "accent-foreground",
        destructive => "destructive",
        destructive_foreground => "destructive-foreground",
        border => "border",
        input => "input",
        ring => "ring",
        chart_1 => "chart-1",
        chart_2 => "chart-2",
        chart_3 => "chart-3",
        chart_4 => "chart-4",
        chart_5 => "chart-5",
        sidebar => "sidebar",
        sidebar_foreground => "sidebar-foreground",
        sidebar_primary => "sidebar-primary",
        sidebar_primary_foreground => "sidebar-primary-foreground",
        sidebar_accent => "sidebar-accent",
        sidebar_accent_foreground => "sidebar-accent-foreground",
        sidebar_border => "sidebar-border",
        sidebar_ring => "sidebar-ring",
    }
}

token_struct! {
    /// Terminal colours. `ansi-0`..`ansi-15` are black…bright-white.
    TerminalPalette {
        foreground => "foreground",
        background => "background",
        cursor => "cursor",
        cursor_text => "cursor-text",
        selection => "selection",
        selection_foreground => "selection-foreground",
        ansi_0 => "ansi-0",
        ansi_1 => "ansi-1",
        ansi_2 => "ansi-2",
        ansi_3 => "ansi-3",
        ansi_4 => "ansi-4",
        ansi_5 => "ansi-5",
        ansi_6 => "ansi-6",
        ansi_7 => "ansi-7",
        ansi_8 => "ansi-8",
        ansi_9 => "ansi-9",
        ansi_10 => "ansi-10",
        ansi_11 => "ansi-11",
        ansi_12 => "ansi-12",
        ansi_13 => "ansi-13",
        ansi_14 => "ansi-14",
        ansi_15 => "ansi-15",
    }
}

impl TerminalPalette {
    pub fn ansi(&self) -> [Rgba; 16] {
        [
            self.ansi_0,
            self.ansi_1,
            self.ansi_2,
            self.ansi_3,
            self.ansi_4,
            self.ansi_5,
            self.ansi_6,
            self.ansi_7,
            self.ansi_8,
            self.ansi_9,
            self.ansi_10,
            self.ansi_11,
            self.ansi_12,
            self.ansi_13,
            self.ansi_14,
            self.ansi_15,
        ]
    }

    fn set_ansi(&mut self, colors: [u32; 16]) {
        for (i, c) in colors.into_iter().enumerate() {
            self.set(&format!("ansi-{i}"), Rgba::from_u32(c));
        }
    }

    /// Terminal colours derived from a UI palette.
    pub fn derive(ui: &UiPalette, appearance: Appearance) -> Self {
        let mut p = Self::default_for(appearance);
        p.background = ui.background;
        p.foreground = ui.foreground;
        p.cursor = ui.primary;
        p.cursor_text = ui.primary_foreground;
        p.selection = ui.primary.with_alpha(0.28);
        p.selection_foreground = ui.foreground;
        p
    }

    pub fn default_for(appearance: Appearance) -> Self {
        let mut p = Self::default();
        match appearance {
            Appearance::Dark => {
                p.set_ansi([
                    0x27272a, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xd4d4d8, 0x52525b, 0xfca5a5,
                    0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xfafafa,
                ]);
            }
            Appearance::Light => {
                p.background = Rgba::from_u32(0xffffff);
                p.foreground = Rgba::from_u32(0x09090b);
                p.cursor = Rgba::from_u32(0x18181b);
                p.cursor_text = Rgba::from_u32(0xffffff);
                p.selection = Rgba::from_u32(0x2563eb).with_alpha(0.22);
                p.selection_foreground = p.foreground;
                p.set_ansi([
                    0x18181b, 0xdc2626, 0x16a34a, 0xa16207, 0x2563eb, 0x9333ea, 0x0891b2, 0x71717a, 0x52525b, 0xef4444,
                    0x22c55e, 0xca8a04, 0x3b82f6, 0xa855f7, 0x06b6d4, 0x27272a,
                ]);
            }
        }
        p
    }
}

impl Default for TerminalPalette {
    fn default() -> Self {
        let fg = Rgba::from_u32(0xfafafa);
        let bg = Rgba::from_u32(0x09090b);
        let mut p = Self {
            foreground: fg,
            background: bg,
            cursor: fg,
            cursor_text: bg,
            selection: Rgba::from_u32(0x3f3f46).with_alpha(0.7),
            selection_foreground: fg,
            ansi_0: bg,
            ansi_1: bg,
            ansi_2: bg,
            ansi_3: bg,
            ansi_4: bg,
            ansi_5: bg,
            ansi_6: bg,
            ansi_7: bg,
            ansi_8: bg,
            ansi_9: bg,
            ansi_10: bg,
            ansi_11: bg,
            ansi_12: bg,
            ansi_13: bg,
            ansi_14: bg,
            ansi_15: bg,
        };
        p.set_ansi([
            0x27272a, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xd4d4d8, 0x52525b, 0xfca5a5,
            0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xfafafa,
        ]);
        p
    }
}

impl UiPalette {
    /// shadcn "neutral" tokens, the baseline every partial theme is filled from.
    pub fn base(appearance: Appearance) -> Self {
        let c = |s: &str| Rgba::parse(s).expect("valid built-in colour");
        let mut p = match appearance {
            Appearance::Light => Self {
                background: c("oklch(1 0 0)"),
                foreground: c("oklch(0.145 0 0)"),
                card: c("oklch(1 0 0)"),
                card_foreground: c("oklch(0.145 0 0)"),
                popover: c("oklch(1 0 0)"),
                popover_foreground: c("oklch(0.145 0 0)"),
                primary: c("oklch(0.205 0 0)"),
                primary_foreground: c("oklch(0.985 0 0)"),
                secondary: c("oklch(0.97 0 0)"),
                secondary_foreground: c("oklch(0.205 0 0)"),
                muted: c("oklch(0.97 0 0)"),
                muted_foreground: c("oklch(0.556 0 0)"),
                accent: c("oklch(0.97 0 0)"),
                accent_foreground: c("oklch(0.205 0 0)"),
                destructive: c("oklch(0.577 0.245 27.325)"),
                destructive_foreground: c("oklch(0.985 0 0)"),
                border: c("oklch(0.922 0 0)"),
                input: c("oklch(0.922 0 0)"),
                ring: c("oklch(0.708 0 0)"),
                chart_1: c("oklch(0.646 0.222 41.116)"),
                chart_2: c("oklch(0.6 0.118 184.704)"),
                chart_3: c("oklch(0.398 0.07 227.392)"),
                chart_4: c("oklch(0.828 0.189 84.429)"),
                chart_5: c("oklch(0.769 0.188 70.08)"),
                sidebar: c("oklch(0.985 0 0)"),
                sidebar_foreground: c("oklch(0.145 0 0)"),
                sidebar_primary: c("oklch(0.205 0 0)"),
                sidebar_primary_foreground: c("oklch(0.985 0 0)"),
                sidebar_accent: c("oklch(0.97 0 0)"),
                sidebar_accent_foreground: c("oklch(0.205 0 0)"),
                sidebar_border: c("oklch(0.922 0 0)"),
                sidebar_ring: c("oklch(0.708 0 0)"),
            },
            Appearance::Dark => Self {
                background: c("oklch(0.145 0 0)"),
                foreground: c("oklch(0.985 0 0)"),
                card: c("oklch(0.205 0 0)"),
                card_foreground: c("oklch(0.985 0 0)"),
                popover: c("oklch(0.205 0 0)"),
                popover_foreground: c("oklch(0.985 0 0)"),
                primary: c("oklch(0.922 0 0)"),
                primary_foreground: c("oklch(0.205 0 0)"),
                secondary: c("oklch(0.269 0 0)"),
                secondary_foreground: c("oklch(0.985 0 0)"),
                muted: c("oklch(0.269 0 0)"),
                muted_foreground: c("oklch(0.708 0 0)"),
                accent: c("oklch(0.269 0 0)"),
                accent_foreground: c("oklch(0.985 0 0)"),
                destructive: c("oklch(0.704 0.191 22.216)"),
                destructive_foreground: c("oklch(0.985 0 0)"),
                border: c("oklch(1 0 0 / 10%)"),
                input: c("oklch(1 0 0 / 15%)"),
                ring: c("oklch(0.556 0 0)"),
                chart_1: c("oklch(0.488 0.243 264.376)"),
                chart_2: c("oklch(0.696 0.17 162.48)"),
                chart_3: c("oklch(0.769 0.188 70.08)"),
                chart_4: c("oklch(0.627 0.265 303.9)"),
                chart_5: c("oklch(0.645 0.246 16.439)"),
                sidebar: c("oklch(0.205 0 0)"),
                sidebar_foreground: c("oklch(0.985 0 0)"),
                sidebar_primary: c("oklch(0.488 0.243 264.376)"),
                sidebar_primary_foreground: c("oklch(0.985 0 0)"),
                sidebar_accent: c("oklch(0.269 0 0)"),
                sidebar_accent_foreground: c("oklch(0.985 0 0)"),
                sidebar_border: c("oklch(1 0 0 / 10%)"),
                sidebar_ring: c("oklch(0.556 0 0)"),
            },
        };
        p.destructive_foreground = Rgba::from_u32(0xffffff);
        p
    }

    /// Fills the sidebar tokens (often omitted by older themes) from the
    /// matching core tokens.
    pub fn fill_missing(&mut self, set: &HashSet<String>) {
        let pairs: [(&str, &str); 8] = [
            ("sidebar", "card"),
            ("sidebar-foreground", "card-foreground"),
            ("sidebar-primary", "primary"),
            ("sidebar-primary-foreground", "primary-foreground"),
            ("sidebar-accent", "accent"),
            ("sidebar-accent-foreground", "accent-foreground"),
            ("sidebar-border", "border"),
            ("sidebar-ring", "ring"),
        ];
        for (target, source) in pairs {
            if !set.contains(target) && set.contains(source) {
                let value = self.get(source).expect("known token");
                self.set(target, value);
            }
        }
        if !set.contains("destructive-foreground") && set.contains("destructive") {
            self.destructive_foreground = Rgba::from_u32(0xffffff);
        }
    }
}

impl Default for UiPalette {
    fn default() -> Self {
        Self::base(Appearance::Dark)
    }
}

/// A complete theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub appearance: Appearance,
    /// Corner radius in px (`--radius`).
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default)]
    pub font_sans: Option<String>,
    #[serde(default)]
    pub font_mono: Option<String>,
    #[serde(default)]
    pub ui: UiPalette,
    #[serde(default)]
    pub terminal: TerminalPalette,
    /// Where the theme came from (built-in, file path, plugin id).
    #[serde(skip)]
    pub source: String,
}

/// Rejects radii the renderer cannot use (`NaN`, `inf` and negative values parse fine).
pub(crate) fn sane_radius(r: f32) -> Option<f32> {
    r.is_finite().then(|| r.clamp(0.0, 64.0))
}

fn default_radius() -> f32 {
    10.0
}

impl Theme {
    /// Parses the RedShell TOML theme format. Missing UI tokens fall back to
    /// the shadcn baseline and a missing `[terminal]` table is derived.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let raw: toml::Table = toml::from_str(text)?;
        let appearance = match raw.get("appearance").and_then(|v| v.as_str()) {
            Some("light") => Appearance::Light,
            _ => Appearance::Dark,
        };
        let mut ui = UiPalette::base(appearance);
        let mut set = HashSet::new();
        if let Some(table) = raw.get("ui").and_then(|v| v.as_table()) {
            for (k, v) in table {
                if let Some(c) = v.as_str().and_then(Rgba::parse)
                    && ui.set(k, c)
                {
                    set.insert(k.clone());
                }
            }
        }
        ui.fill_missing(&set);
        let mut terminal = TerminalPalette::derive(&ui, appearance);
        if let Some(table) = raw.get("terminal").and_then(|v| v.as_table()) {
            for (k, v) in table {
                if let Some(c) = v.as_str().and_then(Rgba::parse) {
                    terminal.set(k, c);
                }
            }
            if !table.contains_key("selection-foreground") {
                terminal.selection_foreground = terminal.foreground;
            }
        }
        let s = |k: &str| raw.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let id = s("id").ok_or_else(|| anyhow::anyhow!("theme is missing `id`"))?;
        Ok(Self {
            name: s("name").unwrap_or_else(|| id.clone()),
            id,
            appearance,
            radius: raw
                .get("radius")
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                .and_then(|r| sane_radius(r as f32))
                .unwrap_or_else(default_radius),
            font_sans: s("font_sans"),
            font_mono: s("font_mono"),
            ui,
            terminal,
            source: String::new(),
        })
    }

    pub fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }
}
