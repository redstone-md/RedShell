//! Strongly typed configuration.
//!
//! Every field has a default, so a user's `config.toml` only needs to contain
//! what they want to change. Unknown keys are ignored (forward compatible),
//! and [`Settings::load_or_default`] never fails hard: a broken file is
//! reported and the defaults are used, because a terminal that refuses to
//! start over a typo is worse than one that starts with defaults.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Root of the configuration tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub terminal: TerminalSettings,
    pub safety: SafetySettings,
    pub history: HistorySettings,
    pub multiplexer: MultiplexerSettings,
    pub ssh: SshSettings,
    pub agents: AgentSettings,
    pub plugins: PluginSettings,
    /// Keystroke → command id, e.g. `"ctrl-shift-t" = "tab.new"`.
    /// Entries here override (or with an empty value, remove) the defaults.
    pub keybindings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Block,
    Bar,
    Underline,
    Hollow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowBackground {
    #[default]
    Opaque,
    Transparent,
    Blurred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    #[default]
    Cover,
    Contain,
    Fill,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TabBarPosition {
    #[default]
    Top,
    Bottom,
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// Theme id (built-in, from `themes/`, or contributed by a plugin).
    pub theme: String,
    /// Follow the OS light/dark preference using these two themes.
    pub theme_light: Option<String>,
    pub theme_dark: Option<String>,
    pub font_family: String,
    pub font_fallbacks: Vec<String>,
    pub font_size: f32,
    /// Multiplier of the font size.
    pub line_height: f32,
    pub letter_spacing: f32,
    pub font_weight: u16,
    pub bold_is_bright: bool,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    /// Corner radius in px, overrides the theme's `--radius` when set.
    pub radius: Option<f32>,
    /// Inner padding of terminal panes, px.
    pub padding: f32,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    /// Opacity of the terminal background colour (0..=1).
    pub background_opacity: f32,
    pub window_background: WindowBackground,
    /// Optional image painted behind the terminal grid.
    pub background_image: Option<PathBuf>,
    pub background_image_opacity: f32,
    pub background_image_fit: ImageFit,
    pub tab_bar: TabBarPosition,
    pub show_sidebar: bool,
    pub sidebar_width: f32,
    pub show_status_bar: bool,
    /// Dims inactive split panes.
    pub inactive_pane_dim: f32,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "redshell-dark".into(),
            theme_light: None,
            theme_dark: None,
            font_family: default_mono_font().into(),
            font_fallbacks: vec![
                "JetBrains Mono".into(),
                "Cascadia Code".into(),
                "Menlo".into(),
                "DejaVu Sans Mono".into(),
                "monospace".into(),
            ],
            font_size: 14.0,
            line_height: 1.35,
            letter_spacing: 0.0,
            font_weight: 400,
            bold_is_bright: false,
            ui_font_family: default_ui_font().into(),
            ui_font_size: 13.0,
            radius: None,
            padding: 12.0,
            cursor_style: CursorStyle::Block,
            cursor_blink: true,
            background_opacity: 1.0,
            window_background: WindowBackground::Opaque,
            background_image: None,
            background_image_opacity: 0.12,
            background_image_fit: ImageFit::Cover,
            tab_bar: TabBarPosition::Top,
            show_sidebar: true,
            sidebar_width: 264.0,
            show_status_bar: true,
            inactive_pane_dim: 0.35,
        }
    }
}

fn default_mono_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Cascadia Mono"
    } else {
        "DejaVu Sans Mono"
    }
}

fn default_ui_font() -> &'static str {
    if cfg!(target_os = "macos") {
        ".SystemUIFont"
    } else if cfg!(windows) {
        "Segoe UI"
    } else {
        "DejaVu Sans"
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    /// Program to start; empty → platform default (`$SHELL`, `pwsh`, …).
    pub shell: Option<String>,
    pub shell_args: Vec<String>,
    pub working_directory: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub scrollback_lines: usize,
    pub copy_on_select: bool,
    pub visual_bell: bool,
    /// `TERM` exported to child processes.
    pub term: String,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: None,
            shell_args: Vec::new(),
            working_directory: None,
            env: BTreeMap::new(),
            scrollback_lines: 20_000,
            copy_on_select: false,
            visual_bell: true,
            term: "xterm-256color".into(),
        }
    }
}

/// When to ask before closing something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmPolicy {
    /// Always ask. RedShell is meant to be hard to close by accident.
    #[default]
    Always,
    /// Ask only when the session still has a running child process.
    Running,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetySettings {
    pub confirm_close_tab: ConfirmPolicy,
    pub confirm_close_window: ConfirmPolicy,
    pub confirm_quit: ConfirmPolicy,
    /// When set, the user must type this word to confirm closing a window
    /// or quitting (an extra speed bump for long-running sessions).
    pub typed_confirmation: Option<String>,
    /// Warn before pasting text that contains a newline.
    pub confirm_multiline_paste: bool,
}

impl Default for SafetySettings {
    fn default() -> Self {
        Self {
            confirm_close_tab: ConfirmPolicy::Always,
            confirm_close_window: ConfirmPolicy::Always,
            confirm_quit: ConfirmPolicy::Always,
            typed_confirmation: None,
            confirm_multiline_paste: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    pub enabled: bool,
    /// Delete sessions older than this; 0 keeps everything forever.
    pub retain_days: u32,
    /// Raw output kept per session (older bytes are trimmed), in MiB.
    pub max_session_mib: u32,
    /// Re-open the tabs that were open when RedShell last exited.
    pub restore_tabs: bool,
    /// Replay the recorded scrollback into restored tabs.
    pub restore_scrollback: bool,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self { enabled: true, retain_days: 0, max_session_mib: 64, restore_tabs: true, restore_scrollback: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MultiplexerKind {
    #[default]
    Tmux,
    Screen,
}

/// How to reach tmux on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowsMuxBackend {
    /// Native `tmux.exe` on PATH (MSYS2/Cygwin/psmux), else WSL.
    #[default]
    Auto,
    Native,
    Wsl,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MultiplexerSettings {
    pub preferred: MultiplexerKind,
    pub windows_backend: WindowsMuxBackend,
    /// WSL distribution used when `windows_backend` resolves to WSL.
    pub wsl_distribution: Option<String>,
    /// Wrap new local tabs in a multiplexer session automatically so they
    /// survive RedShell restarts.
    pub auto_attach_local: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SshHost {
    pub name: String,
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
    pub jump_host: Option<String>,
    pub extra_args: Vec<String>,
    /// Remote multiplexer to manage on this host (overrides the global one).
    pub multiplexer: Option<MultiplexerKind>,
    /// Attach to (or create) this multiplexer session on connect.
    pub attach_session: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSettings {
    pub program: String,
    pub import_ssh_config: bool,
    pub ssh_config_path: Option<PathBuf>,
    pub hosts: Vec<SshHost>,
    pub keep_alive_secs: u32,
}

impl Default for SshSettings {
    fn default() -> Self {
        Self {
            program: "ssh".into(),
            import_ssh_config: true,
            ssh_config_path: None,
            hosts: Vec::new(),
            keep_alive_secs: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CustomAgent {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AgentSettings {
    /// Extra args per built-in agent id, e.g. `claude = ["--model", "opus"]`.
    pub args: BTreeMap<String, Vec<String>>,
    pub custom: Vec<CustomAgent>,
    /// Hide built-in agents that are not installed.
    pub hide_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PluginSettings {
    /// Plugin ids that must not be loaded.
    pub disabled: Vec<String>,
    /// Additional directories scanned for plugins.
    pub search_paths: Vec<PathBuf>,
}

impl Settings {
    /// Parses TOML text.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        Ok(toml::from_str(text)?)
    }

    pub fn to_toml(&self) -> anyhow::Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads `path`, writing a commented default file when it does not exist.
    /// Returns the settings plus an optional human readable error.
    pub fn load_or_default(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match Self::from_toml(&text) {
                Ok(settings) => (settings, None),
                Err(err) => (Self::default(), Some(format!("{}: {err}", path.display()))),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, DEFAULT_CONFIG_TEMPLATE);
                (Self::default(), None)
            }
            Err(err) => (Self::default(), Some(format!("{}: {err}", path.display()))),
        }
    }

    /// Writes the file atomically (temp file + rename): the config file is
    /// watched, and a reload must never see a half-written file.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, self.to_toml()?)?;
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    /// Clamps values into sane ranges so the renderer never sees nonsense.
    pub fn sanitized(mut self) -> Self {
        // TOML accepts `nan` and `inf`, and `f32::clamp` passes NaN through,
        // so non-finite values are replaced by the default first.
        fn clamp(value: &mut f32, min: f32, max: f32, default: f32) {
            *value = if value.is_finite() { value.clamp(min, max) } else { default };
        }
        let d = AppearanceSettings::default();
        let a = &mut self.appearance;
        clamp(&mut a.font_size, 6.0, 72.0, d.font_size);
        clamp(&mut a.ui_font_size, 9.0, 24.0, d.ui_font_size);
        clamp(&mut a.line_height, 0.8, 3.0, d.line_height);
        clamp(&mut a.letter_spacing, -4.0, 32.0, d.letter_spacing);
        clamp(&mut a.background_opacity, 0.0, 1.0, d.background_opacity);
        clamp(&mut a.background_image_opacity, 0.0, 1.0, d.background_image_opacity);
        clamp(&mut a.inactive_pane_dim, 0.0, 0.9, d.inactive_pane_dim);
        clamp(&mut a.padding, 0.0, 64.0, d.padding);
        clamp(&mut a.sidebar_width, 160.0, 640.0, d.sidebar_width);
        if let Some(radius) = a.radius.as_mut() {
            clamp(radius, 0.0, 64.0, 0.0);
        }
        a.font_weight = a.font_weight.clamp(100, 900);
        self.terminal.scrollback_lines = self.terminal.scrollback_lines.min(1_000_000);
        self
    }
}

/// Written on first start so users discover the knobs.
pub const DEFAULT_CONFIG_TEMPLATE: &str = r#"# RedShell configuration. Every key is optional; delete what you don't change.
# The file is watched: saving it applies changes immediately.
# Full reference: docs/CONFIG.md

[appearance]
theme = "redshell-dark"          # any built-in, file in themes/ (tweakcn CSS or TOML), or plugin theme
# theme_light = "redshell-light"  # follow the OS appearance
# theme_dark  = "redshell-dark"
# font_family = "JetBrains Mono"
font_size = 14.0
line_height = 1.35
cursor_style = "block"           # block | bar | underline | hollow
cursor_blink = true
background_opacity = 1.0
window_background = "opaque"     # opaque | transparent | blurred
# background_image = "~/Pictures/wallpaper.jpg"
background_image_opacity = 0.12
tab_bar = "top"                  # top | bottom | hidden
show_sidebar = true

[terminal]
# shell = "/bin/zsh"
scrollback_lines = 20000
copy_on_select = false

[safety]
confirm_close_tab = "always"     # always | running | never
confirm_close_window = "always"
confirm_quit = "always"
# typed_confirmation = "close"   # require typing a word before quitting

[history]
enabled = true
retain_days = 0                  # 0 = keep forever
restore_tabs = true

[multiplexer]
preferred = "tmux"               # tmux | screen
windows_backend = "auto"         # auto | native | wsl

[ssh]
import_ssh_config = true
# [[ssh.hosts]]
# name = "prod"
# host = "prod.example.com"
# user = "deploy"
# multiplexer = "tmux"
# attach_session = "main"

# [[agents.custom]]
# id = "my-agent"
# name = "My Agent"
# command = "my-agent"

[keybindings]
# "ctrl-shift-t" = "tab.new"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_to_defaults() {
        let parsed = Settings::from_toml(DEFAULT_CONFIG_TEMPLATE).unwrap();
        assert_eq!(parsed.appearance.theme, "redshell-dark");
        assert_eq!(parsed.safety.confirm_quit, ConfirmPolicy::Always);
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let s = Settings::from_toml("[appearance]\nfont_size = 18\n").unwrap();
        assert_eq!(s.appearance.font_size, 18.0);
        assert_eq!(s.terminal.scrollback_lines, 20_000);
    }

    #[test]
    fn roundtrip() {
        let mut s = Settings::default();
        s.ssh.hosts.push(SshHost { name: "a".into(), host: "a.example".into(), ..Default::default() });
        let text = s.to_toml().unwrap();
        assert_eq!(Settings::from_toml(&text).unwrap(), s);
    }

    #[test]
    fn sanitize_replaces_non_finite_values() {
        let s = Settings::from_toml(
            "[appearance]\nfont_size = nan\nline_height = inf\nbackground_opacity = -inf\nradius = nan\nfont_weight = 5\n",
        )
        .unwrap()
        .sanitized();
        let d = AppearanceSettings::default();
        assert_eq!(s.appearance.font_size, d.font_size);
        assert_eq!(s.appearance.line_height, d.line_height);
        assert_eq!(s.appearance.background_opacity, d.background_opacity);
        assert_eq!(s.appearance.radius, Some(0.0));
        assert_eq!(s.appearance.font_weight, 100);
    }

    #[test]
    fn save_is_atomic_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        let mut s = Settings::default();
        s.appearance.font_size = 17.0;
        s.save(&path).unwrap();
        s.appearance.font_size = 18.0;
        s.save(&path).unwrap();
        let (loaded, err) = Settings::load_or_default(&path);
        assert!(err.is_none());
        assert_eq!(loaded.appearance.font_size, 18.0);
        let names: Vec<_> =
            std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["config.toml"], "no temp file left behind");
    }

    #[test]
    fn sanitize_clamps() {
        let mut s = Settings::default();
        s.appearance.font_size = 500.0;
        s.appearance.background_opacity = -1.0;
        let s = s.sanitized();
        assert_eq!(s.appearance.font_size, 72.0);
        assert_eq!(s.appearance.background_opacity, 0.0);
    }
}
