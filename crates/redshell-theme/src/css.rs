//! Importer for shadcn / tweakcn CSS theme exports.
//!
//! Understands the `:root { --token: value; }` and `.dark { … }` blocks that
//! <https://tweakcn.com> and `shadcn` generate, in any colour syntax
//! (oklch, hsl, bare HSL triples, hex, rgb). RedShell-specific extensions:
//! `--terminal-background`, `--terminal-ansi-0` … `--terminal-ansi-15`,
//! `--terminal-cursor`, `--terminal-selection`.

use std::collections::{BTreeMap, HashSet};

use crate::color::Rgba;
use crate::theme::{Appearance, TerminalPalette, Theme, UiPalette, sane_radius};

/// A `selector { --var: value; … }` block.
#[derive(Debug, Default)]
struct VarBlock {
    /// Selector of the block itself (`:root`, `.dark`).
    selector: String,
    /// Selectors and at-rules of the enclosing blocks (`@layer base`,
    /// `@media (prefers-color-scheme: dark)`).
    context: String,
    vars: BTreeMap<String, String>,
}

impl VarBlock {
    fn is_dark(&self) -> bool {
        let sel = self.selector.to_ascii_lowercase();
        sel.contains(".dark")
            || (sel.contains("dark") && sel.contains("data-"))
            || self.context.to_ascii_lowercase().replace(' ', "").contains("prefers-color-scheme:dark")
    }

    fn is_root(&self) -> bool {
        let sel = self.selector.to_ascii_lowercase();
        sel.contains(":root") || sel.split(',').any(|s| matches!(s.trim(), "html" | ".light"))
    }
}

/// Collects the innermost blocks that declare custom properties, however
/// deeply they are nested (`@layer base { :root { … } }`).
fn parse_blocks(css: &str) -> Vec<VarBlock> {
    let css = strip_comments(css);
    let mut blocks = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut selector_start = 0usize;
    let mut body_start = 0usize;
    let mut has_child = false;
    for (i, ch) in css.char_indices() {
        match ch {
            '{' => {
                stack.push(css[selector_start..i].trim().to_owned());
                selector_start = i + 1;
                body_start = i + 1;
                has_child = false;
            }
            '}' => {
                let Some(selector) = stack.pop() else {
                    selector_start = i + 1;
                    continue;
                };
                if !has_child {
                    let body = &css[body_start..i];
                    if body.contains("--") {
                        blocks.push(VarBlock { selector, context: stack.join(" "), vars: parse_vars(body) });
                    }
                }
                // The enclosing block now has a child; it is never "innermost".
                has_child = true;
                selector_start = i + 1;
            }
            ';' => selector_start = i + 1,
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
            let mut value = value.trim();
            if let Some(idx) = value.to_ascii_lowercase().rfind("!important") {
                value = value[..idx].trim_end();
            }
            Some((name.to_owned(), value.to_owned()))
        })
        .collect()
}

/// Substitutes `var(--name)` / `var(--name, fallback)` references, so
/// `--primary: hsl(var(--brand))` or `--ring: var(--primary)` resolve.
fn resolve_vars(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    vars.iter().map(|(k, v)| (k.clone(), substitute(v, vars, 0))).collect()
}

fn substitute(value: &str, vars: &BTreeMap<String, String>, depth: usize) -> String {
    const MAX_DEPTH: usize = 8; // also stops reference cycles
    if depth >= MAX_DEPTH || !value.contains("var(") {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("var(") {
        out.push_str(&rest[..start]);
        let args_start = start + 4;
        // Find the matching close paren (fallbacks may contain parens).
        let mut level = 1usize;
        let mut end = None;
        for (i, c) in rest[args_start..].char_indices() {
            match c {
                '(' => level += 1,
                ')' => {
                    level -= 1;
                    if level == 0 {
                        end = Some(args_start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            out.push_str(&rest[start..]);
            return out;
        };
        let args = &rest[args_start..end];
        let (name, fallback) = match args.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (args.trim(), None),
        };
        let replacement =
            name.strip_prefix("--").and_then(|n| vars.get(n)).map(String::as_str).or(fallback).unwrap_or_default();
        out.push_str(&substitute(replacement, vars, depth + 1));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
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
        radius: vars.get("radius").and_then(|v| length_px(v)).and_then(sane_radius).unwrap_or(10.0),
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
    // Several blocks for the same variant (e.g. a second `:root` holding
    // shadows) are merged in source order.
    let merge = |pick: &dyn Fn(&VarBlock) -> bool| {
        let mut vars = BTreeMap::new();
        let mut found = false;
        for b in blocks.iter().filter(|b| pick(b)) {
            vars.extend(b.vars.clone());
            found = true;
        }
        found.then_some(vars)
    };
    let root = merge(&|b| b.is_root() && !b.is_dark());
    let dark = merge(&|b| b.is_dark());
    match (root, dark) {
        (Some(light), Some(dark)) => {
            // Variables defined only in :root (radius, fonts) are inherited by .dark.
            let mut dark_vars = light.clone();
            dark_vars.extend(dark);
            vec![
                theme_from_vars(
                    format!("{base_id}-light"),
                    format!("{base_name} Light"),
                    &resolve_vars(&light),
                    Appearance::Light,
                ),
                theme_from_vars(
                    format!("{base_id}-dark"),
                    format!("{base_name} Dark"),
                    &resolve_vars(&dark_vars),
                    Appearance::Dark,
                ),
            ]
        }
        (Some(vars), None) | (None, Some(vars)) => {
            vec![theme_from_vars(base_id.to_owned(), base_name.to_owned(), &resolve_vars(&vars), Appearance::Dark)]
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
    fn layered_indirect_and_important() {
        let css = r#"
        @import "tailwindcss";
        @layer base {
          :root {
            --brand: 0 84% 60%;            /* shadcn v3 triple */
            --background: hsl(0 0% 100%) !important;
            --foreground: #111;
            --primary: hsl(var(--brand));
            --ring: var(--primary);
            --accent: var(--missing, #00ff00);
            --muted: color-mix(in oklab, var(--primary) 50%, white);
            --radius: 0.5rem;
          }
          .dark {
            --background: #0a0a0a;
            --foreground: #fafafa;
            --brand: 220 90% 50%;
          }
          * { @apply border-border; }
        }
        @theme inline { --color-background: var(--background); }
        "#;
        let themes = import_css(css, "x", "X");
        assert_eq!(themes.len(), 2);
        let (light, dark) = (&themes[0], &themes[1]);
        assert_eq!(light.ui.background.to_hex(), "#ffffff", "!important stripped");
        assert_eq!(light.appearance, Appearance::Light);
        assert_eq!(light.ui.primary.to_hex(), "#ef4343", "hsl(var(--x)) resolved");
        assert_eq!(light.ui.ring, light.ui.primary, "var() chains resolve");
        assert_eq!(light.ui.accent.to_hex(), "#00ff00", "var() fallback");
        assert_eq!(light.ui.muted, UiPalette::base(Appearance::Light).muted, "color-mix() is skipped");
        assert_eq!(light.radius, 8.0);
        assert_eq!(dark.appearance, Appearance::Dark);
        assert_eq!(dark.ui.background.to_hex(), "#0a0a0a");
        assert_ne!(dark.ui.primary, light.ui.primary, "dark --brand overrides the root one");
    }

    #[test]
    fn media_query_dark_and_cycles() {
        let css = ":root{--background:#fff;--a:var(--b);--b:var(--a);--primary:var(--a, red)}
                   @media (prefers-color-scheme: dark) { :root { --background: #000; } }";
        let themes = import_css(css, "m", "M");
        assert_eq!(themes.len(), 2);
        assert_eq!(themes[0].ui.background.to_hex(), "#ffffff");
        assert_eq!(themes[1].ui.background.to_hex(), "#000000");
    }

    #[test]
    fn nonsense_radius_falls_back() {
        let radius = |r: &str| import_css(&format!(":root{{--background:#fff;--radius:{r}}}"), "r", "R")[0].radius;
        assert_eq!(radius("NaNpx"), 10.0);
        assert_eq!(radius("infpx"), 10.0);
        assert_eq!(radius("-4px"), 0.0);
        assert_eq!(radius("100rem"), 64.0);
        let toml = |r: &str| Theme::from_toml(&format!("id = \"t\"\nradius = {r}\n")).unwrap().radius;
        assert_eq!(toml("nan"), 10.0);
        assert_eq!(toml("-3"), 0.0);
    }

    #[test]
    fn bare_hsl_shadcn_v3() {
        let css = ":root { --background: 0 0% 100%; --foreground: 222.2 84% 4.9%; }";
        let t = &import_css(css, "v3", "V3")[0];
        assert_eq!(t.appearance, Appearance::Light);
        assert_eq!(t.ui.background.to_hex(), "#ffffff");
    }
}
