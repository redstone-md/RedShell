//! The pure parts of the Settings panel: the choices it offers and the
//! edits it makes, kept apart from rendering so they can be tested.

use redshell_core::settings::{
    AppearanceSettings, CloseOnExit, ConfirmPolicy, CursorStyle, ImageFit, MultiplexerKind, TabBarPosition,
    WindowBackground,
};
use redshell_core::{LaunchKind, LaunchProfile};
use redshell_theme::Theme;
use redshell_ui::{IconName, SelectOption};

/// A setting with a few fixed values, offered side by side.
pub trait Choice: Copy + PartialEq + 'static {
    /// Every value, in the order they are offered.
    const ALL: &'static [Self];

    /// What the panel calls the value.
    fn label(self) -> &'static str;

    /// Position of the value in [`Self::ALL`]: the control's key for it.
    fn index(self) -> usize {
        Self::ALL.iter().position(|c| *c == self).unwrap_or_default()
    }
}

/// Implements [`Choice`] for a settings enum: `Type { Variant => "Label", … }`.
macro_rules! choices {
    ($($ty:ident { $($variant:ident => $label:literal),+ $(,)? })*) => {$(
        impl Choice for $ty {
            const ALL: &'static [Self] = &[$($ty::$variant),+];

            fn label(self) -> &'static str {
                match self {
                    $($ty::$variant => $label),+
                }
            }
        }
    )*};
}

choices! {
    WindowBackground { Opaque => "Opaque", Transparent => "Transparent", Blurred => "Blurred" }
    ImageFit { Cover => "Cover", Contain => "Contain", Fill => "Fill", None => "Original" }
    TabBarPosition { Top => "Top", Bottom => "Bottom", Hidden => "Hidden" }
    CursorStyle { Block => "Block", Bar => "Bar", Underline => "Underline", Hollow => "Hollow" }
    CloseOnExit { Graceful => "On success", Always => "Always", Never => "Never" }
    ConfirmPolicy { Always => "Always", MultipleTabs => "Several tabs", Running => "If running", Never => "Never" }
    MultiplexerKind { Tmux => "tmux", Screen => "screen" }
}

/// The pages of the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Appearance,
    Terminal,
    Safety,
    Sessions,
    Servers,
    Keys,
}

impl Tab {
    pub const ALL: [Self; 6] =
        [Self::Appearance, Self::Terminal, Self::Safety, Self::Sessions, Self::Servers, Self::Keys];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Safety => "Safety",
            Self::Sessions => "Sessions",
            Self::Servers => "Servers",
            Self::Keys => "Keybindings",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::Terminal,
            Self::Safety => IconName::Shield,
            Self::Sessions => IconName::History,
            Self::Servers => IconName::Cloud,
            Self::Keys => IconName::Keyboard,
        }
    }
}

/// Whether a font family name looks monospaced (used to list likely
/// terminal fonts first; any font can still be picked).
pub fn looks_monospace(name: &str) -> bool {
    const HINTS: &[&str] = &[
        "mono",
        "code",
        "consol",
        "courier",
        "menlo",
        "monaco",
        "fixed",
        "terminal",
        "term",
        "hack",
        "iosevka",
        "inconsolata",
        "typewriter",
        "nerd font",
        "jetbrains",
        "cascadia",
        "fira",
        "hasklig",
        "victor",
        "plex mono",
    ];
    let lower = name.to_lowercase();
    HINTS.iter().any(|h| lower.contains(h))
}

/// De-duplicated, sorted font names; with `mono_first`, likely monospaced
/// fonts come first. Returns (name, looks monospaced).
pub fn font_choices(mut names: Vec<String>, mono_first: bool) -> Vec<(String, bool)> {
    names.retain(|n| !n.trim().is_empty() && !n.starts_with('.'));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let mut out: Vec<(String, bool)> = names.into_iter().map(|n| (n.clone(), looks_monospace(&n))).collect();
    if mono_first {
        out.sort_by_key(|(_, mono)| !*mono);
    }
    out
}

/// Choices for the Shell setting: the system default, then every local
/// shell profile (the configured shell leads that list even when it is not
/// on `PATH`). Values are programs; the system default is `""`.
pub fn shell_options<'a>(profiles: impl IntoIterator<Item = &'a LaunchProfile>) -> Vec<SelectOption> {
    let system = redshell_core::shell::default_shell();
    let system_name = std::path::Path::new(&system).file_stem().map_or(system.clone(), |s| s.to_string_lossy().into());
    let mut out = vec![SelectOption::new("", format!("System default ({system_name})"))];
    for p in profiles.into_iter().filter(|p| p.kind == LaunchKind::Shell) {
        let program = p.command.program.clone();
        if !out.iter().any(|o| o.value.as_ref() == program) {
            out.push(SelectOption::new(program.clone(), p.name.clone()).detail(program));
        }
    }
    out
}

/// Font weights offered in Settings, by name.
pub const FONT_WEIGHTS: [(u16, &str); 9] = [
    (100, "Thin"),
    (200, "Extra light"),
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "Semibold"),
    (700, "Bold"),
    (800, "Extra bold"),
    (900, "Black"),
];

/// Whether the theme follows the system's light or dark appearance.
pub fn follows_system(a: &AppearanceSettings) -> bool {
    a.theme_light.is_some() || a.theme_dark.is_some()
}

/// Starts or stops following the system appearance. Starting keeps
/// `current` for its own appearance and pairs it with the RedShell theme
/// of the other; stopping keeps `current` as the only theme.
pub fn set_follow_system(a: &mut AppearanceSettings, on: bool, current: &Theme) {
    if on {
        let (light, dark) = if current.is_dark() {
            ("redshell-light", current.id.as_str())
        } else {
            (current.id.as_str(), "redshell-dark")
        };
        a.theme_light = Some(light.into());
        a.theme_dark = Some(dark.into());
    } else {
        a.theme = current.id.clone();
        a.theme_light = None;
        a.theme_dark = None;
    }
}

/// Picks a theme. While following the system, a dark theme becomes the dark
/// choice and a light theme the light one.
pub fn pick_theme(a: &mut AppearanceSettings, theme: &Theme) {
    let id = Some(theme.id.clone());
    match (follows_system(a), theme.is_dark()) {
        (true, true) => a.theme_dark = id,
        (true, false) => a.theme_light = id,
        (false, _) => a.theme = theme.id.clone(),
    }
}

/// The history lengths the Settings stepper offers, shortest first; 0
/// (forever) comes last.
const RETENTION_DAYS: [u32; 7] = [7, 14, 30, 90, 180, 365, 0];

/// Moves `days` to the next longer (`delta > 0`) or shorter choice of
/// [`RETENTION_DAYS`]. A value typed into the file steps to its neighbours.
pub fn step_retention(days: u32, delta: i32) -> u32 {
    let length = |d: u32| if d == 0 { u32::MAX } else { d };
    let next = if delta > 0 {
        RETENTION_DAYS.into_iter().find(|&d| length(d) > length(days))
    } else {
        RETENTION_DAYS.into_iter().rev().find(|&d| length(d) < length(days))
    };
    next.unwrap_or(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use redshell_core::settings::ConfirmPolicy;

    #[test]
    fn monospace_names_are_detected() {
        for name in ["JetBrains Mono", "Fira Code", "DejaVu Sans Mono", "Cascadia Code", "Iosevka Term", "Menlo"] {
            assert!(looks_monospace(name), "{name}");
        }
        for name in ["DejaVu Sans", "Inter", "Noto Serif", "Helvetica Neue"] {
            assert!(!looks_monospace(name), "{name}");
        }
    }

    #[test]
    fn font_choices_sort_dedup_and_put_mono_first() {
        let names = ["Inter", "Fira Code", "inter", "Arial", "Fira Code", ".Hidden", "DejaVu Sans Mono", ""]
            .map(String::from)
            .to_vec();
        let mono: Vec<_> = font_choices(names.clone(), true).into_iter().map(|(n, _)| n).collect();
        assert_eq!(mono, ["DejaVu Sans Mono", "Fira Code", "Arial", "Inter", "inter"]);
        let plain: Vec<_> = font_choices(names, false).into_iter().map(|(n, _)| n).collect();
        assert_eq!(plain, ["Arial", "DejaVu Sans Mono", "Fira Code", "Inter", "inter"]);
    }

    #[test]
    fn shell_options_list_the_default_then_each_shell_once() {
        use redshell_core::settings::TerminalSettings;
        use redshell_core::shell::local_shell_profile;
        let shell = |program: &str| {
            local_shell_profile(&TerminalSettings { shell: Some(program.into()), ..Default::default() })
        };
        let mut agent = shell("/usr/bin/claude");
        agent.kind = LaunchKind::Agent;
        let profiles = [shell("/opt/custom/zsh"), shell("/bin/bash"), shell("/opt/custom/zsh"), agent];
        let options = shell_options(&profiles);
        let values: Vec<&str> = options.iter().map(|o| o.value.as_ref()).collect();
        assert_eq!(values, ["", "/opt/custom/zsh", "/bin/bash"]);
        assert!(options[0].label.starts_with("System default ("));
        assert_eq!(options[1].label.as_ref(), "zsh");
    }

    #[test]
    fn following_the_system_pairs_themes_by_appearance() {
        let themes = redshell_theme::ThemeRegistry::with_builtins();
        let (nord, light) = (themes.resolve("nord").clone(), themes.resolve("redshell-light").clone());
        let mut a = AppearanceSettings { theme: "nord".into(), ..Default::default() };
        set_follow_system(&mut a, true, &nord);
        assert!(follows_system(&a));
        assert_eq!((a.theme_light.as_deref(), a.theme_dark.as_deref()), (Some("redshell-light"), Some("nord")));

        let solarized = themes.resolve("solarized-light").clone();
        pick_theme(&mut a, &solarized);
        assert_eq!(a.theme_light.as_deref(), Some("solarized-light"));
        assert_eq!(a.theme_dark.as_deref(), Some("nord"), "a light pick keeps the dark theme");

        set_follow_system(&mut a, false, &light);
        assert!(!follows_system(&a));
        assert_eq!(a.theme, "redshell-light", "the theme on screen stays");
        pick_theme(&mut a, &nord);
        assert_eq!(a.theme, "nord");
    }

    #[test]
    fn retention_steps_through_the_choices() {
        assert_eq!(step_retention(30, 1), 90);
        assert_eq!(step_retention(30, -1), 14);
        assert_eq!(step_retention(365, 1), 0, "after a year comes forever");
        assert_eq!(step_retention(0, 1), 0);
        assert_eq!(step_retention(0, -1), 365);
        assert_eq!(step_retention(7, -1), 7);
        assert_eq!(step_retention(45, 1), 90, "a typed value steps to a neighbour");
        assert_eq!(step_retention(45, -1), 30);
    }

    #[test]
    fn every_choice_is_offered_once_under_its_own_label() {
        fn check<T: Choice + std::fmt::Debug>() {
            let labels: std::collections::HashSet<_> = T::ALL.iter().map(|c| c.label()).collect();
            assert_eq!(labels.len(), T::ALL.len(), "{:?}", T::ALL);
            for (i, c) in T::ALL.iter().enumerate() {
                assert_eq!(c.index(), i);
            }
        }
        check::<WindowBackground>();
        check::<ImageFit>();
        check::<TabBarPosition>();
        check::<CursorStyle>();
        check::<CloseOnExit>();
        check::<ConfirmPolicy>();
        check::<MultiplexerKind>();
    }
}
