//! Importer for shadcn / tweakcn CSS theme exports.
//!
//! Understands the `:root { --token: value; }` and `.dark { … }` blocks that
//! <https://tweakcn.com> and `shadcn` generate, in any colour syntax
//! (oklch, hsl, bare HSL triples, hex, rgb). RedShell-specific extensions:
//! `--terminal-background`, `--terminal-ansi-0` … `--terminal-ansi-15`,
//! `--terminal-cursor`, `--terminal-selection`.

use std::collections::{BTreeMap, HashSet};

use crate::color::Rgba;
use crate::theme::{Appearance, TerminalPalette, Theme, UiPalette};

/// A `selector { --var: value; … }` block.
#[derive(Debug, Default)]
struct VarBlock {
    selector: String,
    vars: BTreeMap<String, String>,
}

fn parse_blocks(css: &str) -> Vec<VarBlock> {
    let css = strip_comments(css);
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut selector_start = 0usize;
    let mut body_start = 0usize;
    let mut selector = String::new();
    for (i, ch) in css.char_indices() {
        match ch {
            '{' => {
                depth += 1;
                // Only innermost blocks hold variables; remember the latest selector.
                selector = css[selector_start..i].trim().to_owned();
                body_start = i + 1;
            }
            '}' => {
                if body_start > 0 && body_start <= i {
                    let body = &css[body_start..i];
                    if body.contains("--") && !body.contains('{') {
                        blocks.push(VarBlock { selector: selector.clone(), vars: parse_vars(body) });
                    }
                }
                depth = depth.saturating_sub(1);
                selector_start = i + 1;
                body_start = 0;
            }
            ';' if depth == 0 => selector_start = i + 1,
            _ => {}
        }
    }
    blocks
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn parse_vars(body: &str) -> BTreeMap<String, String> {
    body.split(';')
        .filter_map(|decl| {
            let (name, value) = decl.split_once(':')?;
            let name = name.trim().strip_prefix("--")?;
            Some((name.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn length_px(value: &str) -> Option<f32> {
    let v = value.trim();
    if let Some(n) = v.strip_suffix("rem") {
        return n.trim().parse::<f32>().ok().map(|r| r * 16.0);
    }
    if let Some(n) = v.strip_suffix("px") {
        return n.trim().parse().ok();
    }
    v.parse().ok()
}

fn first_font(value: &str) -> Option<String> {
    let first = value.split(',').next()?.trim().trim_matches(['"', '\'']);
    (!first.is_empty() && !first.starts_with("ui-") && first != "sans-serif" && first != "monospace")
        .then(|| first.to_owned())
}

fn theme_from_vars(id: String, name: String, vars: &BTreeMap<String, String>, fallback: Appearance) -> Theme {
    let appearance = vars
        .get("background")
        .and_then(|v| Rgba::parse(v))
        .map(|bg| if bg.is_dark() { Appearance::Dark } else { Appearance::Light })
        .unwrap_or(fallback);
    let mut ui = UiPalette::base(appearance);
    let mut set = HashSet::new();
    for token in UiPalette::TOKENS {
        if let Some(c) = vars.get(*token).and_then(|v| Rgba::parse(v)) {
            ui.set(token, c);
            set.insert((*token).to_owned());
        }
    }
    ui.fill_missing(&set);
    let mut terminal = TerminalPalette::derive(&ui, appearance);
    for token in TerminalPalette::TOKENS {
        if let Some(c) = vars.get(&format!("terminal-{token}")).and_then(|v| Rgba::parse(v)) {
            terminal.set(token, c);
        }
    }
    Theme {
        id,
        name,
        appearance,
        radius: vars.get("radius").and_then(|v| length_px(v)).unwrap_or(10.0),
        font_sans: vars.get("font-sans").and_then(|v| first_font(v)),
        font_mono: vars.get("font-mono").and_then(|v| first_font(v)),
        ui,
        terminal,
        source: String::new(),
    }
}

/// Imports every theme variant found in a CSS file.
///
/// `base_id`/`base_name` name the theme; when both a light (`:root`) and a
/// dark (`.dark`) block exist they become `<id>-light` and `<id>-dark`.
pub fn import_css(css: &str, base_id: &str, base_name: &str) -> Vec<Theme> {
    let blocks = parse_blocks(css);
    let root = blocks.iter().find(|b| b.selector.contains(":root")).map(|b| &b.vars);
    let dark = blocks.iter().find(|b| b.selector.contains(".dark")).map(|b| &b.vars);
    match (root, dark) {
        (Some(light), Some(dark)) => {
            // Variables defined only in :root (radius, fonts) are inherited by .dark.
            let mut dark_vars = light.clone();
            dark_vars.extend(dark.clone());
            vec![
                theme_from_vars(format!("{base_id}-light"), format!("{base_name} Light"), light, Appearance::Light),
                theme_from_vars(format!("{base_id}-dark"), format!("{base_name} Dark"), &dark_vars, Appearance::Dark),
            ]
        }
        (Some(vars), None) | (None, Some(vars)) => {
            vec![theme_from_vars(base_id.to_owned(), base_name.to_owned(), vars, Appearance::Dark)]
        }
        (None, None) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
    /* tweakcn export */
    :root {
      --background: oklch(1 0 0);
      --foreground: oklch(0.145 0 0);
      --primary: oklch(0.637 0.237 25.331);
      --radius: 0.5rem;
      --font-sans: "Geist", ui-sans-serif, sans-serif;
    }
    .dark {
      --background: oklch(0.145 0 0);
      --foreground: oklch(0.985 0 0);
      --primary: oklch(0.704 0.191 22.216);
      --terminal-ansi-1: #ff0000;
    }
    @theme inline { --color-background: var(--background); }
    "#;

    #[test]
    fn imports_light_and_dark() {
        let themes = import_css(SAMPLE, "sample", "Sample");
        assert_eq!(themes.len(), 2);
        let (light, dark) = (&themes[0], &themes[1]);
        assert_eq!(light.id, "sample-light");
        assert_eq!(light.appearance, Appearance::Light);
        assert_eq!(dark.appearance, Appearance::Dark);
        assert_eq!(light.radius, 8.0);
        assert_eq!(dark.radius, 8.0, "radius inherited from :root");
        assert_eq!(light.font_sans.as_deref(), Some("Geist"));
        assert_eq!(dark.terminal.ansi_1.to_hex(), "#ff0000");
        assert_eq!(dark.terminal.cursor, dark.ui.primary);
        assert_eq!(dark.ui.sidebar_primary, dark.ui.primary, "sidebar filled from core tokens");
    }

    #[test]
    fn bare_hsl_shadcn_v3() {
        let css = ":root { --background: 0 0% 100%; --foreground: 222.2 84% 4.9%; }";
        let t = &import_css(css, "v3", "V3")[0];
        assert_eq!(t.appearance, Appearance::Light);
        assert_eq!(t.ui.background.to_hex(), "#ffffff");
    }
}
