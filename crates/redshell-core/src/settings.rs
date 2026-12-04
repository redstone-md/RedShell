//! Strongly typed configuration.
//!
//! Every field has a default, so a user's `config.toml` only needs to contain
//! what they want to change. Unknown keys are ignored (forward compatible),
//! and [`SettingsFile`] never fails hard: a broken file is reported and the
//! defaults are used, because a terminal that refuses to start over a typo is
//! worse than one that starts with defaults. Changes are written back into
//! the user's file in place, and never while it is broken.

mod edit;
mod file;
pub mod ssh;
pub mod ssh_wire;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::IntoDeserializer;
use serde::{Deserialize, Deserializer, Serialize};

pub use file::SettingsFile;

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
    pub updates: UpdateSettings,
    /// The RedShell servers the desktop connects to.
    pub remote: RemoteSettings,
    /// `redshell-server` only; the desktop ignores it.
    pub server: ServerSettings,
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

/// A block of the sidebar. `appearance.sidebar_sections` lists the ones
/// shown, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSection {
    /// Open tabs.
    Sessions,
    Shells,
    Agents,
    /// SSH hosts.
    Hosts,
    /// Sessions on RedShell servers.
    Servers,
    /// tmux / screen sessions on this computer.
    Multiplexer,
    /// Recorded sessions that are no longer open.
    Recent,
}

impl SidebarSection {
    /// Every section, in canonical order.
    pub const ALL: [Self; 7] =
        [Self::Sessions, Self::Shells, Self::Agents, Self::Hosts, Self::Servers, Self::Multiplexer, Self::Recent];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Open sessions",
            Self::Shells => "Shells",
            Self::Agents => "AI agents",
            Self::Hosts => "SSH hosts",
            Self::Servers => "Servers",
            Self::Multiplexer => "Multiplexer",
            Self::Recent => "Recent",
        }
    }
}

/// Reads `sidebar_sections` leniently: names this version doesn't know (say,
/// from a newer config) and repeats are dropped instead of failing the file.
/// Saving a change keeps the unknown names in the file.
fn sidebar_sections<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SidebarSection>, D::Error> {
    let mut out = Vec::new();
    for name in Vec::<String>::deserialize(d)? {
        let parsed: Result<SidebarSection, serde::de::value::Error> =
            SidebarSection::deserialize(name.as_str().into_deserializer());
        if let Ok(section) = parsed
            && !out.contains(&section)
        {
            out.push(section);
        }
    }
    Ok(out)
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
    /// Opacity of the terminal background colour (0..=1) in a transparent or
    /// blurred window; an opaque window ignores it.
    pub background_opacity: f32,
    pub window_background: WindowBackground,
    /// Optional image painted behind the terminal grid.
    pub background_image: Option<PathBuf>,
    pub background_image_opacity: f32,
    pub background_image_fit: ImageFit,
    pub tab_bar: TabBarPosition,
    pub show_sidebar: bool,
    pub sidebar_width: f32,
    /// Sidebar sections shown, in order.
    #[serde(deserialize_with = "sidebar_sections")]
    pub sidebar_sections: Vec<SidebarSection>,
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
            sidebar_sections: vec![SidebarSection::Sessions, SidebarSection::Hosts],
            show_status_bar: true,
            inactive_pane_dim: 0.35,
        }
    }
}

impl AppearanceSettings {
    /// Allowed `sidebar_width` range, in px.
    pub const SIDEBAR_WIDTH: (f32, f32) = (160.0, 640.0);

    /// `width` clamped into [`Self::SIDEBAR_WIDTH`].
    pub fn clamp_sidebar_width(width: f32) -> f32 {
        width.clamp(Self::SIDEBAR_WIDTH.0, Self::SIDEBAR_WIDTH.1)
    }

    /// Allowed terminal font sizes, in px.
    pub const FONT_SIZE: (f32, f32) = (6.0, 72.0);

    /// `size` clamped into [`Self::FONT_SIZE`].
    pub fn clamp_font_size(size: f32) -> f32 {
        size.clamp(Self::FONT_SIZE.0, Self::FONT_SIZE.1)
    }

    /// Sections on screen right now: none while the sidebar is hidden.
    pub fn visible_sidebar_sections(&self) -> &[SidebarSection] {
        if self.show_sidebar { &self.sidebar_sections } else { &[] }
    }

    /// Shows or hides one sidebar section. A section turned on is inserted
    /// before the first listed section that follows it in canonical order,
    /// so the order of the others is kept.
    pub fn set_sidebar_section(&mut self, section: SidebarSection, on: bool) {
        let list = &mut self.sidebar_sections;
        if !on {
            list.retain(|s| *s != section);
            return;
        }
        if list.contains(&section) {
            return;
        }
        let rank = |s: SidebarSection| SidebarSection::ALL.iter().position(|x| *x == s);
        let at = list.iter().position(|s| rank(*s) > rank(section)).unwrap_or(list.len());
        list.insert(at, section);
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
    /// Load RedShell's integration script into bash, zsh, fish and
    /// PowerShell automatically (see [`crate::shell_integration`]).
    pub shell_integration: bool,
    /// Whether a pane closes by itself when its program exits.
    pub close_on_exit: CloseOnExit,
    /// Paste Image copies a clipboard image to the SSH host a pane runs on
    /// and types its path there.
    pub paste_image_upload: bool,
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
            shell_integration: true,
            close_on_exit: CloseOnExit::Graceful,
            paste_image_upload: true,
        }
    }
}

/// What happens to a pane when its program exits (Windows Terminal's
/// `closeOnExit`). A pane that stays open shows how the program ended, with
/// Restart and Close buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseOnExit {
    /// Close when the program succeeded or the user stopped it with Ctrl+C;
    /// keep a pane whose program failed, so its error can be read.
    #[default]
    Graceful,
    Always,
    Never,
}

impl CloseOnExit {
    /// Exit status of a Windows program ended by Ctrl+C (`STATUS_CONTROL_C_EXIT`).
    const WINDOWS_CTRL_C: i32 = 0xC000_013A_u32 as i32;
    /// Exit status a Unix shell reports for a program ended by Ctrl+C (128 + SIGINT).
    const UNIX_CTRL_C: i32 = 130;

    /// Whether a pane whose program exited with `code` closes. A program
    /// killed by a signal reports 128 + the signal number, so only SIGINT
    /// (130) closes a graceful pane; SIGTERM (143), SIGHUP (129) and an
    /// unknown status (`None`) count as failures.
    pub fn closes(self, code: Option<i32>) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Graceful => matches!(code, Some(0 | Self::UNIX_CTRL_C | Self::WINDOWS_CTRL_C)),
        }
    }
}

/// When to ask before closing something. Tabs and panes whose programs have
/// all exited close without asking, whatever the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmPolicy {
    Always,
    /// Ask when more than one tab would close, or when a program other than
    /// the idle shell is running. For a single tab this is `Running`.
    MultipleTabs,
    /// Ask only when a program other than the idle shell is running.
    Running,
    Never,
}

impl ConfirmPolicy {
    /// Whether closing `tabs` open tabs asks first; `running` is true when a
    /// program other than the idle shell runs in one of them.
    pub fn asks(self, running: bool, tabs: usize) -> bool {
        match self {
            Self::Always => true,
            Self::MultipleTabs => running || tabs > 1,
            Self::Running => running,
            Self::Never => false,
        }
    }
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
            confirm_close_tab: ConfirmPolicy::Running,
            confirm_close_window: ConfirmPolicy::MultipleTabs,
            confirm_quit: ConfirmPolicy::MultipleTabs,
            typed_confirmation: None,
            confirm_multiline_paste: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    pub enabled: bool,
    /// Delete recordings that ended more than this many days ago (pinned
    /// sessions and open tabs are kept); 0 keeps everything forever.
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
        Self { enabled: true, retain_days: 30, max_session_mib: 64, restore_tabs: true, restore_scrollback: true }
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

/// One `[[ssh.hosts]]` entry. Empty fields stay out of config.toml, so an
/// entry that only overrides a few fields of a `~/.ssh/config` alias reads
/// as just those fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SshHost {
    pub name: String,
    /// Empty: the name is a `~/.ssh/config` alias, which ssh resolves.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
    pub jump_host: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// Remote multiplexer to manage on this host (overrides the global one).
    pub multiplexer: Option<MultiplexerKind>,
    /// Attach to (or create) this multiplexer session on connect.
    pub attach_session: Option<String>,
    /// Folder the host is listed under in the sidebar and pickers.
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Forward the local ssh agent to the host in its tabs (`ssh -A`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forward_agent: bool,
    /// Shell command run on the host after login, before the session or
    /// the login shell the tab would otherwise get.
    pub startup_command: Option<String>,
    /// Ports forwarded through the host, each by a tunnel of its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<PortForward>,
}

/// Which way a [`PortForward`] carries connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ForwardKind {
    /// A port here reaches `target` as seen from the host (`ssh -L`).
    #[default]
    Local,
    /// A port on the host reaches `target` as seen from here (`ssh -R`).
    Remote,
    /// A SOCKS proxy here that connects out from the host (`ssh -D`).
    Dynamic,
}

/// One `forwards` entry of an SSH host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PortForward {
    pub kind: ForwardKind,
    /// Address the forwarded port listens on; empty: ssh's default (loopback).
    pub bind_address: Option<String>,
    pub bind_port: u16,
    /// Where connections go; local and remote forwards only.
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    /// Name shown instead of the ports.
    pub label: Option<String>,
    /// Start the tunnel when RedShell starts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_start: bool,
}

impl PortForward {
    /// `[bind:]port`, as ssh's forwarding specifications start.
    pub fn bind(&self) -> String {
        match &self.bind_address {
            Some(address) => format!("{}:{}", bracketed(address), self.bind_port),
            None => self.bind_port.to_string(),
        }
    }

    /// `host:port` of the target, for local and remote forwards.
    pub fn target(&self) -> Option<String> {
        let host = self.target_host.as_deref().filter(|_| self.kind != ForwardKind::Dynamic)?;
        Some(format!("{}:{}", bracketed(host), self.target_port?))
    }

    /// Where connections go: `8080 → db:5432`, or the bind of a SOCKS proxy.
    pub fn route(&self) -> String {
        match self.target() {
            Some(target) => format!("{} → {target}", self.bind()),
            None => self.bind(),
        }
    }

    /// Its label, or else its kind and route: `Remote 8080 → localhost:3000`.
    pub fn title(&self) -> String {
        self.label.clone().unwrap_or_else(|| format!("{} {}", self.kind.label(), self.route()))
    }
}

impl ForwardKind {
    pub const ALL: [Self; 3] = [Self::Local, Self::Remote, Self::Dynamic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Remote => "Remote",
            Self::Dynamic => "SOCKS",
        }
    }
}

/// `address` as ssh reads it inside a forwarding specification: an IPv6
/// address in brackets.
fn bracketed(address: &str) -> String {
    if address.contains(':') { format!("[{address}]") } else { address.to_owned() }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSettings {
    pub program: String,
    pub import_ssh_config: bool,
    pub ssh_config_path: Option<PathBuf>,
    pub hosts: Vec<SshHost>,
    pub keep_alive_secs: u32,
    /// Ask for passwords, passphrases and new host keys in a RedShell
    /// dialog (and fill them in from the system keychain) instead of in the
    /// terminal. Needs OpenSSH 8.4 or newer; older clients keep asking in
    /// the terminal.
    pub askpass: bool,
}

impl Default for SshSettings {
    fn default() -> Self {
        Self {
            program: "ssh".into(),
            import_ssh_config: true,
            ssh_config_path: None,
            hosts: Vec::new(),
            keep_alive_secs: 30,
            askpass: true,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look for a newer release on GitHub once a day. Nothing is downloaded.
    pub check: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { check: true }
    }
}

/// The `[remote]` section: the RedShell servers whose sessions the desktop
/// opens as tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteSettings {
    pub servers: Vec<RemoteServer>,
}

/// One `[[remote.servers]]` entry. The device token it signs in with is in
/// the system keychain, never in this file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteServer {
    pub name: String,
    /// `https://…`, or `http://` to this computer only.
    pub url: String,
}

/// The `[server]` section, read by `redshell-server` from its own config
/// directory. Values stay strings here so a typo never stops the desktop
/// from loading the file; the server parses and checks them at start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerSettings {
    /// Address and port to listen on. Anything but loopback needs TLS.
    pub listen: String,
    /// The HTTPS origin clients use (`https://box.tailnet.ts.net`): setup
    /// links, Origin checks, passkeys and push.
    pub public_url: Option<String>,
    /// PEM certificate chain and private key for built-in TLS.
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    /// Peers (IP addresses) whose `X-Forwarded-For` names the real client.
    pub trusted_proxies: Vec<String>,
    /// How long an agent's permission request waits for an answer.
    pub approval_timeout_secs: u64,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:4747".into(),
            public_url: None,
            tls_cert: None,
            tls_key: None,
            trusted_proxies: Vec::new(),
            approval_timeout_secs: 600,
        }
    }
}

impl Settings {
    /// Parses TOML text.
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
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
        let (min, max) = AppearanceSettings::FONT_SIZE;
        clamp(&mut a.font_size, min, max, d.font_size);
        clamp(&mut a.ui_font_size, 9.0, 24.0, d.ui_font_size);
        clamp(&mut a.line_height, 0.8, 3.0, d.line_height);
        clamp(&mut a.letter_spacing, -4.0, 32.0, d.letter_spacing);
        clamp(&mut a.background_opacity, 0.0, 1.0, d.background_opacity);
        clamp(&mut a.background_image_opacity, 0.0, 1.0, d.background_image_opacity);
        clamp(&mut a.inactive_pane_dim, 0.0, 0.9, d.inactive_pane_dim);
        clamp(&mut a.padding, 0.0, 64.0, d.padding);
        let (min, max) = AppearanceSettings::SIDEBAR_WIDTH;
        clamp(&mut a.sidebar_width, min, max, d.sidebar_width);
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
sidebar_sections = ["sessions", "hosts"]  # sessions | shells | agents | hosts | servers | multiplexer | recent

[terminal]
# shell = "/bin/zsh"
scrollback_lines = 20000
copy_on_select = false
shell_integration = true         # report folders and prompts from bash, zsh, fish and PowerShell
close_on_exit = "graceful"       # graceful (close unless it failed) | always | never
paste_image_upload = true        # Paste Image uploads clipboard images to SSH hosts

[safety]
confirm_close_tab = "running"    # always | multiple_tabs | running | never
confirm_close_window = "multiple_tabs"
confirm_quit = "multiple_tabs"
# typed_confirmation = "close"   # require typing a word before quitting

[history]
enabled = true
retain_days = 30                 # 0 = keep forever; pinned sessions are always kept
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

[updates]
check = true                     # look for a newer release once a day; nothing is downloaded

# [[remote.servers]]             # RedShell servers; sign in from Settings → Servers
# name = "Pi"
# url = "https://box.example.ts.net"

[keybindings]
# "ctrl-shift-t" = "tab.new"

# [server]                       # read by redshell-server only
# listen = "127.0.0.1:4747"      # anything but loopback needs tls_cert and tls_key
# public_url = "https://box.example.ts.net"
# trusted_proxies = ["127.0.0.1"]
# approval_timeout_secs = 600
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_to_defaults() {
        let parsed = Settings::from_toml(DEFAULT_CONFIG_TEMPLATE).unwrap();
        let d = Settings::default();
        assert_eq!(parsed.appearance.theme, "redshell-dark");
        assert_eq!(parsed.safety, d.safety);
        assert_eq!(parsed.history, d.history);
        assert_eq!(parsed.terminal, d.terminal);
        assert_eq!(parsed.server, d.server);
    }

    #[test]
    fn server_section_is_optional_and_lenient() {
        let s = Settings::from_toml("[server]\nlisten = \"0.0.0.0:443\"\ntrusted_proxies = [\"127.0.0.1\"]\n").unwrap();
        assert_eq!(s.server.listen, "0.0.0.0:443");
        assert_eq!(s.server.trusted_proxies, ["127.0.0.1"]);
        assert_eq!(s.server.approval_timeout_secs, 600);
        assert_eq!(Settings::default().server.listen, "127.0.0.1:4747");
    }

    #[test]
    fn servers_are_listed_by_name_and_address() {
        let s =
            Settings::from_toml("[[remote.servers]]\nname = \"Pi\"\nurl = \"https://pi.example.ts.net\"\n").unwrap();
        assert_eq!(s.remote.servers, [RemoteServer { name: "Pi".into(), url: "https://pi.example.ts.net".into() }]);
        assert!(Settings::default().remote.servers.is_empty());
    }

    #[test]
    fn closing_asks_by_default_only_when_work_would_be_lost() {
        let s = SafetySettings::default();
        assert!(!s.confirm_close_tab.asks(false, 1), "an idle tab closes at once");
        assert!(s.confirm_close_tab.asks(true, 1), "a running program asks");
        assert!(!s.confirm_close_window.asks(false, 1));
        assert!(s.confirm_close_window.asks(false, 2), "several tabs ask");
        assert!(s.confirm_quit.asks(true, 1));
        assert!(!s.confirm_quit.asks(false, 1));
    }

    #[test]
    fn every_confirm_policy() {
        use ConfirmPolicy::*;
        let cases = [(false, 1), (true, 1), (false, 3), (true, 3)];
        let asks = |p: ConfirmPolicy| cases.map(|(running, tabs)| p.asks(running, tabs));
        assert_eq!(asks(Always), [true, true, true, true]);
        assert_eq!(asks(MultipleTabs), [false, true, true, true]);
        assert_eq!(asks(Running), [false, true, false, true]);
        assert_eq!(asks(Never), [false, false, false, false]);
        let s = Settings::from_toml("[safety]\nconfirm_quit = \"multiple_tabs\"\n").unwrap();
        assert_eq!(s.safety.confirm_quit, MultipleTabs);
    }

    #[test]
    fn close_on_exit_decides_by_exit_status() {
        use CloseOnExit::*;
        for (code, graceful) in [
            (Some(0), true),
            (Some(130), true),
            (Some(0xC000_013A_u32 as i32), true),
            (Some(1), false),
            (Some(127), false),
            (None, false),
        ] {
            assert_eq!(Graceful.closes(code), graceful, "{code:?}");
            assert!(Always.closes(code));
            assert!(!Never.closes(code));
        }
        assert_eq!(TerminalSettings::default().close_on_exit, Graceful);
    }

    #[test]
    fn history_is_kept_for_a_month_by_default() {
        let h = HistorySettings::default();
        assert_eq!((h.retain_days, h.max_session_mib), (30, 64));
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
        let text = toml::to_string(&s).unwrap();
        assert_eq!(Settings::from_toml(&text).unwrap(), s);
    }

    #[test]
    fn forwards_read_as_ssh_writes_them() {
        let db = PortForward {
            bind_port: 5433,
            target_host: Some("db.internal".into()),
            target_port: Some(5432),
            ..Default::default()
        };
        assert_eq!(db.route(), "5433 → db.internal:5432");
        assert_eq!(db.title(), "Local 5433 → db.internal:5432");
        let v6 = PortForward { bind_address: Some("::1".into()), target_host: Some("fe80::1".into()), ..db.clone() };
        assert_eq!(v6.route(), "[::1]:5433 → [fe80::1]:5432");
        // A SOCKS proxy has no target, whatever the entry says.
        let socks = PortForward { kind: ForwardKind::Dynamic, label: Some("Proxy".into()), ..db };
        assert_eq!((socks.target(), socks.route(), socks.title()), (None, "5433".into(), "Proxy".into()));
    }

    #[test]
    fn unset_host_options_stay_out_of_the_file() {
        let host = SshHost {
            name: "a".into(),
            forwards: vec![PortForward { kind: ForwardKind::Dynamic, bind_port: 1080, ..Default::default() }],
            ..Default::default()
        };
        let text = toml::to_string(&host).unwrap();
        assert_eq!(text, "name = \"a\"\n\n[[forwards]]\nkind = \"dynamic\"\nbind_port = 1080\n");
        assert_eq!(toml::from_str::<SshHost>(&text).unwrap(), host);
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
    fn sidebar_sections_default_and_order() {
        assert_eq!(
            Settings::from_toml(DEFAULT_CONFIG_TEMPLATE).unwrap().appearance.sidebar_sections,
            [SidebarSection::Sessions, SidebarSection::Hosts]
        );
        let s = Settings::from_toml("[appearance]\nsidebar_sections = [\"recent\", \"multiplexer\", \"sessions\"]\n")
            .unwrap();
        assert_eq!(
            s.appearance.sidebar_sections,
            [SidebarSection::Recent, SidebarSection::Multiplexer, SidebarSection::Sessions]
        );
        let empty = Settings::from_toml("[appearance]\nsidebar_sections = []\n").unwrap();
        assert!(empty.appearance.sidebar_sections.is_empty());
    }

    #[test]
    fn sidebar_sections_skip_unknown_and_repeated_names() {
        let s = Settings::from_toml(
            "[appearance]\nfont_size = 18\nsidebar_sections = [\"hosts\", \"widgets\", \"hosts\", \"agents\"]\n",
        )
        .unwrap();
        assert_eq!(s.appearance.sidebar_sections, [SidebarSection::Hosts, SidebarSection::Agents]);
        assert_eq!(s.appearance.font_size, 18.0, "the rest of the file still loads");
    }

    #[test]
    fn toggling_a_sidebar_section_keeps_the_user_order() {
        use SidebarSection::*;
        let mut a = AppearanceSettings { sidebar_sections: vec![Hosts, Sessions], ..Default::default() };
        a.set_sidebar_section(Shells, true);
        assert_eq!(a.sidebar_sections, [Shells, Hosts, Sessions]);
        a.set_sidebar_section(Recent, true);
        assert_eq!(a.sidebar_sections, [Shells, Hosts, Sessions, Recent]);
        a.set_sidebar_section(Recent, true);
        assert_eq!(a.sidebar_sections, [Shells, Hosts, Sessions, Recent], "no duplicates");
        a.set_sidebar_section(Hosts, false);
        assert_eq!(a.sidebar_sections, [Shells, Sessions, Recent]);
        a.show_sidebar = false;
        assert!(a.visible_sidebar_sections().is_empty());
    }

    #[test]
    fn sidebar_width_is_clamped() {
        assert_eq!(AppearanceSettings::clamp_sidebar_width(20.0), 160.0);
        assert_eq!(AppearanceSettings::clamp_sidebar_width(300.0), 300.0);
        let mut s = Settings::default();
        s.appearance.sidebar_width = 5000.0;
        assert_eq!(s.sanitized().appearance.sidebar_width, 640.0);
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
