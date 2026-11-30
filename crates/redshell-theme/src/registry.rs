//! Theme registry: built-ins, user theme directory and plugin contributions.

use std::collections::BTreeMap;
use std::path::Path;

use crate::css::import_css;
use crate::theme::Theme;

/// Built-in theme sources, embedded at compile time.
const BUILTIN: &[(&str, &str, &str)] = &[
    ("redshell", "RedShell", include_str!("../themes/redshell.css")),
    ("neutral", "Neutral", include_str!("../themes/neutral.css")),
    ("nebula", "Nebula", include_str!("../themes/nebula.css")),
    ("", "", include_str!("../themes/catppuccin-mocha.toml")),
    ("", "", include_str!("../themes/tokyo-night.toml")),
    ("", "", include_str!("../themes/nord.toml")),
    ("", "", include_str!("../themes/gruvbox-dark.toml")),
    ("", "", include_str!("../themes/rose-pine.toml")),
    ("", "", include_str!("../themes/solarized-light.toml")),
];

/// Id used when nothing else resolves.
pub const FALLBACK_THEME: &str = "redshell-dark";

#[derive(Debug, Clone, Default)]
pub struct ThemeRegistry {
    themes: BTreeMap<String, Theme>,
}

impl ThemeRegistry {
    /// Registry pre-filled with the built-in themes.
    pub fn with_builtins() -> Self {
        let mut reg = Self::default();
        for (id, name, src) in BUILTIN {
            let loaded = if id.is_empty() {
                Theme::from_toml(src).map(|t| vec![t]).unwrap_or_default()
            } else {
                import_css(src, id, name)
            };
            for mut theme in loaded {
                theme.source = "built-in".into();
                reg.insert(theme);
            }
        }
        reg
    }

    pub fn insert(&mut self, theme: Theme) {
        self.themes.insert(theme.id.clone(), theme);
    }

    /// Loads one theme file (`.css` tweakcn export or `.toml`).
    pub fn load_file(&mut self, path: &Path) -> anyhow::Result<Vec<String>> {
        let text = std::fs::read_to_string(path)?;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("theme").to_owned();
        let mut themes = match path.extension().and_then(|e| e.to_str()) {
            Some("css") => import_css(&text, &stem, &title_case(&stem)),
            Some("toml") => vec![Theme::from_toml(&text)?],
            _ => anyhow::bail!("unsupported theme file {}", path.display()),
        };
        if themes.is_empty() {
            anyhow::bail!("no theme variables found in {}", path.display());
        }
        let ids = themes.iter().map(|t| t.id.clone()).collect();
        for theme in themes.drain(..) {
            let mut theme = theme;
            theme.source = path.display().to_string();
            self.insert(theme);
        }
        Ok(ids)
    }

    /// Loads every theme in a directory, returning per-file errors.
    pub fn load_dir(&mut self, dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut errors = Vec::new();
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if matches!(path.extension().and_then(|e| e.to_str()), Some("css" | "toml"))
                && let Err(err) = self.load_file(&path)
            {
                errors.push(err.to_string());
            }
        }
        errors
    }

    /// Looks a theme up by id; unknown ids fall back to the default theme.
    pub fn resolve(&self, id: &str) -> &Theme {
        self.themes
            .get(id)
            .or_else(|| self.themes.get(FALLBACK_THEME))
            .or_else(|| self.themes.values().next())
            .expect("registry always contains the built-in themes")
    }

    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.themes.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Theme> {
        self.themes.values()
    }

    pub fn ids(&self) -> Vec<String> {
        self.themes.keys().cloned().collect()
    }
}

fn title_case(s: &str) -> String {
    s.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_load() {
        let reg = ThemeRegistry::with_builtins();
        for id in
            ["redshell-dark", "redshell-light", "neutral-dark", "nebula", "nord", "tokyo-night", "solarized-light"]
        {
            assert!(reg.get(id).is_some(), "missing {id}: have {:?}", reg.ids());
        }
        assert!(!reg.resolve("redshell-light").is_dark());
        assert_eq!(reg.resolve("does-not-exist").id, FALLBACK_THEME);
    }
}
