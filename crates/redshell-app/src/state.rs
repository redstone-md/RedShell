//! Application-wide state (a GPUI global): settings, themes, history,
//! plugins and launch providers.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, BorrowAppContext, Global, WindowAppearance};
use redshell_agents::AgentRegistry;
use redshell_core::shell::local_shell_profile;
use redshell_core::{AppEvent, AppPaths, LaunchKind, LaunchProfile, LaunchProvider, Settings};
use redshell_history::HistoryStore;
use redshell_plugin::{PluginAction, PluginContext, PluginHost, PluginInfo};
use redshell_remote::{MuxClient, MuxTarget, SshProvider};
use redshell_theme::{Theme, ThemeRegistry};
use redshell_ui::ActiveTheme;

pub struct AppState {
    pub paths: AppPaths,
    pub settings: Settings,
    pub problems: Vec<String>,
    pub themes: ThemeRegistry,
    pub history: Option<Arc<HistoryStore>>,
    pub plugins: PluginHost,
    pub agents: AgentRegistry,
    pub ssh: SshProvider,
    /// A recording the next new window opens instead of a fresh shell
    /// ("open in new window" from the history lists).
    pub pending_recording: Option<redshell_core::SessionId>,
    settings_mtime: Option<SystemTime>,
    themes_mtime: Option<SystemTime>,
}

impl Global for AppState {}

fn mtime(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Newest modification time of a directory or any file directly in it.
fn dir_mtime(path: &std::path::Path) -> Option<SystemTime> {
    let own = mtime(path);
    let files = std::fs::read_dir(path).ok()?.flatten().filter_map(|e| e.metadata().and_then(|m| m.modified()).ok());
    files.chain(own).max()
}

/// A tiny built-in plugin: shows that features plug in through the same API
/// third-party plugins use.
struct BuiltinSnippets;

impl redshell_plugin::Plugin for BuiltinSnippets {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "builtin-snippets".into(),
            name: "Snippets".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Handy command snippets".into(),
            author: "RedShell".into(),
        }
    }

    fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()> {
        ctx.snippet("git: pretty log", "git log --oneline --graph --decorate --all");
        ctx.snippet("git: undo last commit (keep changes)", "git reset --soft HEAD~1");
        ctx.snippet("docker: running containers", "docker ps --format 'table {{.Names}}\\t{{.Status}}\\t{{.Ports}}'");
        ctx.snippet("disk usage of current dir", "du -sh -- * | sort -h");
        ctx.snippet("listening ports", if cfg!(windows) { "netstat -ano | findstr LISTENING" } else { "ss -tulpn" });
        ctx.snippet("tmux: attach or create 'main'", "tmux new-session -A -s main");
        Ok(())
    }
}

impl AppState {
    pub fn load() -> Self {
        let paths = AppPaths::discover();
        let mut problems = Vec::new();
        if let Err(err) = paths.ensure() {
            problems.push(format!("cannot create config directories: {err}"));
        }
        let (settings, err) = Settings::load_or_default(&paths.settings_file());
        problems.extend(err);
        let settings = settings.sanitized();

        let mut themes = ThemeRegistry::with_builtins();
        problems.extend(themes.load_dir(&paths.themes_dir()));

        let history = if settings.history.enabled {
            match HistoryStore::open(&paths.history_db(), settings.history.max_session_mib) {
                Ok(store) => {
                    if let Err(err) = store.prune(settings.history.retain_days) {
                        problems.push(format!("history prune: {err:#}"));
                    }
                    Some(store)
                }
                Err(err) => {
                    problems.push(format!("history disabled: {err:#}"));
                    None
                }
            }
        } else {
            None
        };

        let mut plugins = PluginHost::new(settings.plugins.disabled.clone());
        plugins.register(Box::new(BuiltinSnippets));
        plugins.load_dir(&paths.plugins_dir());
        for dir in &settings.plugins.search_paths {
            plugins.load_dir(dir);
        }
        problems.extend(plugins.errors().iter().cloned());
        for theme in plugins.contributions().themes.clone() {
            themes.insert(theme);
        }

        let agents = AgentRegistry::detect(&settings.agents);
        let ssh = SshProvider::new(&settings.ssh);
        let settings_mtime = mtime(&paths.settings_file());
        let themes_mtime = dir_mtime(&paths.themes_dir());

        Self {
            paths,
            settings,
            problems,
            themes,
            history,
            plugins,
            agents,
            ssh,
            pending_recording: None,
            settings_mtime,
            themes_mtime,
        }
    }

    /// Picks the theme id for the current OS appearance.
    pub fn theme_id(&self, appearance: WindowAppearance) -> String {
        let a = &self.settings.appearance;
        let dark = matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let follow = if dark { a.theme_dark.clone() } else { a.theme_light.clone() };
        follow.unwrap_or_else(|| a.theme.clone())
    }

    pub fn active_theme(&self, appearance: WindowAppearance) -> Theme {
        self.themes.resolve(&self.theme_id(appearance)).clone()
    }

    /// Default local shell profile.
    pub fn default_profile(&self) -> LaunchProfile {
        local_shell_profile(&self.settings.terminal)
    }

    /// A new local tab, optionally wrapped in a multiplexer session so it
    /// survives restarts (`multiplexer.auto_attach_local`).
    pub fn new_local_profile(&self, cwd: Option<PathBuf>) -> LaunchProfile {
        let mut profile = self.default_profile();
        if self.settings.multiplexer.auto_attach_local {
            let client = self.local_mux();
            if client.locally_available() {
                let name = format!("redshell-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
                profile = client.attach_profile(&name);
            }
        }
        if cwd.is_some() {
            profile.command.cwd = cwd;
        }
        profile
    }

    pub fn local_mux(&self) -> MuxClient {
        let target = MuxTarget::local(&self.settings.multiplexer);
        MuxClient::new(target, self.settings.multiplexer.preferred)
    }

    /// Every launchable profile from every provider.
    pub fn all_profiles(&self) -> Vec<LaunchProfile> {
        let mut out = vec![self.default_profile()];
        // Other shells that exist on this machine.
        let candidates: &[&str] = if cfg!(windows) {
            &["pwsh.exe", "powershell.exe", "cmd.exe", "wsl.exe", "bash.exe"]
        } else {
            &["bash", "zsh", "fish", "nu", "sh"]
        };
        for shell in candidates {
            if let Ok(path) = which::which(shell) {
                let mut settings = self.settings.terminal.clone();
                settings.shell = Some(path.display().to_string());
                settings.shell_args.clear();
                let p = local_shell_profile(&settings);
                if !out.iter().any(|o| o.id == p.id) {
                    out.push(p);
                }
            }
        }
        out.extend(self.agents.profiles());
        out.extend(self.ssh.profiles());
        out.extend(self.plugins.contributions().profiles.iter().cloned());
        out
    }

    pub fn profiles_of(&self, kind: LaunchKind) -> Vec<LaunchProfile> {
        self.all_profiles().into_iter().filter(|p| p.kind == kind).collect()
    }

    pub fn find_profile(&self, id: &str) -> Option<LaunchProfile> {
        self.all_profiles().into_iter().find(|p| p.id == id)
    }

    pub fn emit(&mut self, event: AppEvent) {
        self.plugins.emit(&event);
    }

    pub fn drain_plugin_actions(&self) -> Vec<(String, PluginAction)> {
        self.plugins.drain_actions()
    }

    /// Returns `true` when config.toml or the themes folder changed on disk.
    pub fn poll_changes(&mut self) -> bool {
        let s = mtime(&self.paths.settings_file());
        let t = dir_mtime(&self.paths.themes_dir());
        let changed = s != self.settings_mtime || t != self.themes_mtime;
        self.settings_mtime = s;
        self.themes_mtime = t;
        changed
    }

    /// Re-reads config.toml and the themes folder.
    pub fn reload(&mut self) {
        self.problems.clear();
        let (settings, err) = Settings::load_or_default(&self.paths.settings_file());
        self.problems.extend(err);
        self.settings = settings.sanitized();
        let mut themes = ThemeRegistry::with_builtins();
        self.problems.extend(themes.load_dir(&self.paths.themes_dir()));
        for theme in self.plugins.contributions().themes.clone() {
            themes.insert(theme);
        }
        self.themes = themes;
        self.agents = AgentRegistry::detect(&self.settings.agents);
        self.ssh = SshProvider::new(&self.settings.ssh);
        self.settings_mtime = mtime(&self.paths.settings_file());
        self.themes_mtime = dir_mtime(&self.paths.themes_dir());
    }

    /// Persists the current settings (and remembers the mtime so the watcher
    /// doesn't treat our own write as an external edit).
    pub fn save(&mut self) {
        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.problems.push(format!("saving settings: {err:#}"));
        }
        self.settings_mtime = mtime(&self.paths.settings_file());
    }
}

/// Installs the theme global from the current state.
pub fn apply_theme(cx: &mut App) {
    let appearance = cx.window_appearance();
    let state = cx.global::<AppState>();
    let theme = ActiveTheme::new(state.active_theme(appearance), &state.settings.appearance);
    cx.set_global(theme);
}

/// Mutates settings, saves them and re-applies everything that depends on them.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    cx.update_global::<AppState, _>(|state, _| {
        f(&mut state.settings);
        state.settings = std::mem::take(&mut state.settings).sanitized();
        state.save();
    });
    after_settings_change(cx);
}

/// Re-applies theme and keybindings, and repaints all windows.
pub fn after_settings_change(cx: &mut App) {
    apply_theme(cx);
    let keys = cx.global::<AppState>().settings.keybindings.clone();
    crate::commands::install_keybindings(cx, &keys);
    cx.refresh_windows();
}

impl AppState {
    /// Multiplexer targets: `local` plus one per SSH host.
    pub fn mux_targets(&self) -> Vec<(String, String)> {
        let local = MuxTarget::local(&self.settings.multiplexer).label();
        let mut out = vec![("local".to_owned(), format!("This computer ({local})"))];
        out.extend(self.ssh.hosts().iter().map(|h| (format!("ssh:{}", h.host.name), h.host.name.clone())));
        out
    }

    pub fn mux_client(&self, key: &str) -> Option<MuxClient> {
        if key == "local" {
            return Some(self.local_mux());
        }
        let name = key.strip_prefix("ssh:")?;
        let host = self.ssh.find(name)?;
        let kind = host.host.multiplexer.unwrap_or(self.settings.multiplexer.preferred);
        Some(MuxClient::new(MuxTarget::Remote(Box::new(host.clone())), kind))
    }
}
