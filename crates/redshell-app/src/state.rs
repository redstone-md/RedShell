//! Application-wide state (a GPUI global): settings, themes, history,
//! plugins and launch providers.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, BorrowAppContext, Global, Hsla, WindowAppearance, WindowBackgroundAppearance};
use redshell_agents::AgentRegistry;
use redshell_app::askpass::Broker;
use redshell_app::secrets::Secrets;
use redshell_core::settings::SettingsFile;
use redshell_core::settings::{AppearanceSettings, WindowBackground};
use redshell_core::shell::local_shell_profile;
use redshell_core::{AppEvent, AppPaths, LaunchKind, LaunchProfile, LaunchProvider, Settings};
use redshell_history::HistoryStore;
use redshell_plugin::{PluginAction, PluginContext, PluginHost, PluginInfo};
use redshell_remote::{Askpass, GENERATED_SESSION_PREFIX, MuxClient, MuxTarget, SshProvider};
use redshell_theme::{Rgba, Theme, ThemeRegistry};
use redshell_ui::ActiveTheme;

use crate::mux_listings::MuxListings;

pub struct AppState {
    pub paths: AppPaths,
    pub settings: Settings,
    pub problems: Vec<String>,
    pub themes: ThemeRegistry,
    pub history: Option<Arc<HistoryStore>>,
    pub plugins: PluginHost,
    pub agents: AgentRegistry,
    pub ssh: SshProvider,
    /// Stored SSH passwords and passphrases. Keychain calls block: use it
    /// off the UI thread (`cx.background_spawn`), e.g. `rename_host` and
    /// `forget_host` when the host editor renames or deletes a host.
    pub secrets: Arc<Secrets>,
    /// Answers ssh's prompts (see [`redshell_app::askpass`]); `None` until
    /// [`Self::start_askpass`], or when it could not start.
    pub askpass: Option<Arc<Broker>>,
    /// A recording the next new window opens instead of a fresh shell
    /// ("open in new window" from the history lists).
    pub pending_recording: Option<redshell_core::SessionId>,
    /// Last known tmux / screen sessions of each target.
    pub mux_listings: MuxListings,
    /// Every launchable profile, see [`AppState::all_profiles`].
    profiles: Vec<LaunchProfile>,
    settings_file: SettingsFile,
    /// Why the last settings change wasn't saved, until a window reports it
    /// (see [`AppState::take_save_failure`]).
    save_failure: Option<String>,
    /// The user was told that changes aren't saved while config.toml is
    /// broken. Every reload resets it, so it is said once per broken file.
    warned_unsaved: bool,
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
        Self::load_from(AppPaths::discover())
    }

    /// Loads everything from the files below `paths`.
    fn load_from(paths: AppPaths) -> Self {
        let mut problems = Vec::new();
        if let Err(err) = paths.ensure() {
            problems.push(format!("Couldn't create the settings folders: {err}"));
        }
        let (settings_file, settings) = SettingsFile::open(paths.settings_file());
        problems.extend(settings_file.error().map(unsaved_problem));
        let settings = settings.sanitized();

        let mut themes = ThemeRegistry::with_builtins();
        problems.extend(themes.load_dir(&paths.themes_dir()));

        let history = if settings.history.enabled {
            match HistoryStore::open(&paths.history_db(), settings.history.max_session_mib) {
                Ok(store) => {
                    if let Err(err) = store.prune(settings.history.retain_days) {
                        problems.push(format!("Couldn't remove old history: {err:#}"));
                    }
                    Some(store)
                }
                Err(err) => {
                    problems.push(format!("History is off because it couldn't be opened: {err:#}"));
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

        let mut state = Self {
            paths,
            settings,
            problems,
            themes,
            history,
            plugins,
            agents,
            ssh,
            secrets: Arc::new(Secrets::keychain()),
            askpass: None,
            pending_recording: None,
            mux_listings: MuxListings::default(),
            profiles: Vec::new(),
            settings_file,
            save_failure: None,
            warned_unsaved: false,
            settings_mtime,
            themes_mtime,
        };
        state.refresh_profiles();
        state
    }

    /// Starts the askpass broker, with RedShell itself as ssh's helper.
    pub fn start_askpass(&mut self) {
        let started = std::env::current_exe().and_then(|exe| Broker::start(self.secrets.clone(), exe));
        match started {
            Ok(broker) => {
                self.askpass = Some(Arc::new(broker));
                self.ssh = self.ssh_provider();
            }
            Err(err) => log::warn!("SSH prompts stay in the terminal, askpass didn't start: {err}"),
        }
    }

    /// The SSH hosts, answering ssh's prompts when `ssh.askpass` is on.
    fn ssh_provider(&self) -> SshProvider {
        let settings = &self.settings.ssh;
        let broker = self.askpass.as_ref().filter(|_| settings.askpass);
        if let Some(broker) = broker {
            broker.probe(&settings.program);
        }
        SshProvider::new(settings).with_askpass(broker.map(|b| Askpass(b.clone())))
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
                let name = format!("{GENERATED_SESSION_PREFIX}{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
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

    /// Every launchable profile from every provider: the default shell, the
    /// other shells installed here, agents, SSH hosts and plugin profiles.
    ///
    /// Detecting shells searches `PATH` for several programs, so the list is
    /// built by [`Self::refresh_profiles`] whenever something it depends on
    /// changes (loading, reloading or changing settings) and never while
    /// rendering.
    pub fn all_profiles(&self) -> &[LaunchProfile] {
        &self.profiles
    }

    pub fn profiles_of(&self, kind: LaunchKind) -> impl Iterator<Item = &LaunchProfile> {
        self.profiles.iter().filter(move |p| p.kind == kind)
    }

    pub fn find_profile(&self, id: &str) -> Option<LaunchProfile> {
        self.profiles.iter().find(|p| p.id == id).cloned()
    }

    /// Rebuilds the cached [`Self::all_profiles`] list.
    fn refresh_profiles(&mut self) {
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
        self.profiles = out;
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

    /// Re-reads config.toml and the themes folder. A config.toml that
    /// doesn't load leaves the current settings in place and returns why.
    pub fn reload(&mut self) -> Result<(), String> {
        self.problems.clear();
        self.warned_unsaved = false;
        self.settings_mtime = mtime(self.settings_file.path());
        let loaded = self.settings_file.reload().map(|settings| self.settings = settings.sanitized());
        if let Err(err) = &loaded {
            self.problems.push(unsaved_problem(err));
        }
        let theme_problems = self.reload_themes();
        self.problems.extend(theme_problems);
        self.agents = AgentRegistry::detect(&self.settings.agents);
        self.ssh = self.ssh_provider();
        self.refresh_profiles();
        loaded
    }

    /// Re-reads the themes folder (plugin themes stay) and returns the
    /// files that failed to load.
    pub fn reload_themes(&mut self) -> Vec<String> {
        let mut themes = ThemeRegistry::with_builtins();
        let problems = themes.load_dir(&self.paths.themes_dir());
        for theme in self.plugins.contributions().themes.clone() {
            themes.insert(theme);
        }
        self.themes = themes;
        self.themes_mtime = dir_mtime(&self.paths.themes_dir());
        problems
    }

    /// Mutates the settings, sanitizes and saves them, and refreshes what
    /// is derived from them. Returns the settings from before.
    pub fn update_settings(&mut self, f: impl FnOnce(&mut Settings)) -> Settings {
        let old = self.settings.clone();
        f(&mut self.settings);
        self.settings = std::mem::take(&mut self.settings).sanitized();
        if self.settings != old {
            self.save(&old);
        }
        // Only the shell and SSH settings change the profiles (searching PATH
        // for shells, reading ~/.ssh/config).
        if self.settings.ssh != old.ssh {
            self.ssh = self.ssh_provider();
        }
        if self.settings.terminal != old.terminal || self.settings.ssh != old.ssh {
            self.refresh_profiles();
        }
        old
    }

    /// Writes what changed since `old` into config.toml. While the file is
    /// broken nothing is written: the change lives in memory only, and the
    /// user is told so once.
    fn save(&mut self, old: &Settings) {
        if self.settings_file.error().is_some() {
            if !self.warned_unsaved {
                self.warned_unsaved = true;
                self.save_failure = Some(
                    "config.toml has an error, so changes apply only until it is reloaded or RedShell restarts. \
                     Fix the file to save changes again."
                        .into(),
                );
            }
            return;
        }
        let path = self.settings_file.path();
        // An edit the watcher hasn't picked up yet must still be reloaded,
        // so our own write only counts as seen when there was none.
        let unseen_edit = mtime(path) != self.settings_mtime;
        match self.settings_file.save_changes(old, &self.settings) {
            Ok(()) if !unseen_edit => self.settings_mtime = mtime(path),
            Ok(()) => {}
            Err(err) => self.save_failure = Some(format!("{err:#}")),
        }
    }

    /// Why the last settings change wasn't saved, reported once.
    pub fn take_save_failure(&mut self) -> Option<String> {
        self.save_failure.take()
    }
}

/// The lasting problem shown while config.toml doesn't load.
fn unsaved_problem(error: &str) -> String {
    format!("{error}. Until it is fixed, settings changes apply but aren't saved.")
}

/// Installs the theme global from the current state.
pub fn apply_theme(cx: &mut App) {
    let appearance = cx.window_appearance();
    let state = cx.global::<AppState>();
    let theme = ActiveTheme::new(state.active_theme(appearance), &state.settings.appearance);
    cx.set_global(theme);
}

/// Mutates settings, saves them and re-applies what depends on the parts
/// that changed.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let old = cx.update_global::<AppState, _>(|state, _| state.update_settings(f));
    let changes = Reapply::between(&old, &cx.global::<AppState>().settings);
    if changes != Reapply::NOTHING {
        reapply(cx, changes);
    }
}

/// Re-applies everything that depends on the settings: after loading or
/// reloading them.
pub fn after_settings_change(cx: &mut App) {
    reapply(cx, Reapply::EVERYTHING);
}

/// What a settings change has to apply again, beyond repainting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reapply {
    theme: bool,
    keybindings: bool,
    window_background: bool,
    update_checks: bool,
    /// Tunnels whose forward changed or went away stop.
    tunnels: bool,
    /// Servers connect and disconnect to match `[remote]`.
    servers: bool,
}

impl Reapply {
    const NOTHING: Self = Self {
        theme: false,
        keybindings: false,
        window_background: false,
        update_checks: false,
        tunnels: false,
        servers: false,
    };
    const EVERYTHING: Self = Self {
        theme: true,
        keybindings: true,
        window_background: true,
        update_checks: true,
        tunnels: true,
        servers: true,
    };

    fn between(old: &Settings, new: &Settings) -> Self {
        if old == new {
            return Self::NOTHING;
        }
        Self {
            theme: old.appearance != new.appearance,
            keybindings: old.keybindings != new.keybindings,
            window_background: old.appearance.window_background != new.appearance.window_background,
            update_checks: old.updates != new.updates,
            tunnels: old.ssh != new.ssh,
            servers: old.remote != new.remote,
        }
    }
}

/// Applies `changes` and repaints all windows.
fn reapply(cx: &mut App, changes: Reapply) {
    if changes.theme {
        apply_theme(cx);
    }
    if changes.keybindings {
        let keys = cx.global::<AppState>().settings.keybindings.clone();
        crate::commands::install_keybindings(cx, &keys);
    }
    if changes.window_background {
        apply_window_background(cx);
    }
    if changes.tunnels {
        crate::tunnels::Tunnels::reconcile(cx);
    }
    if changes.update_checks {
        crate::update::Updater::sync(cx);
    }
    // Not yet there while the settings are first applied, before it starts.
    if changes.servers && cx.has_global::<crate::servers::Servers>() {
        crate::servers::Servers::reconcile(cx);
    }
    cx.refresh_windows();
}

/// Applies `window_background` to every open window. Deferred, because a
/// settings change usually comes from inside one of those windows' updates.
fn apply_window_background(cx: &mut App) {
    let background = window_background_appearance(cx.global::<AppState>().settings.appearance.window_background);
    cx.defer(move |cx| {
        for handle in cx.windows() {
            if let Err(err) = handle.update(cx, |_, window, _| window.set_background_appearance(background)) {
                log::warn!("cannot apply the window background: {err:#}");
            }
        }
    });
}

/// The platform window background for a `window_background` setting.
pub fn window_background_appearance(background: WindowBackground) -> WindowBackgroundAppearance {
    match background {
        WindowBackground::Opaque => WindowBackgroundAppearance::Opaque,
        WindowBackground::Transparent => WindowBackgroundAppearance::Transparent,
        WindowBackground::Blurred => WindowBackgroundAppearance::Blurred,
    }
}

/// How opaque each surface of the window is painted: the one compositing
/// rule for the terminal area and the chrome (tab bar, sidebar, status bar).
/// Every surface paints its own background exactly once through it, so
/// alphas never stack.
///
/// An opaque window paints everything solid and ignores `background_opacity`.
/// A transparent or blurred window paints the terminal base colour at
/// `background_opacity` and the chrome slightly more opaque, so its text stays
/// readable over a busy desktop. The background image is drawn over the
/// terminal base at its own opacity in every mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    opaque: bool,
    terminal: f32,
    chrome: f32,
}

impl Surfaces {
    /// Share of the remaining transparency the chrome closes.
    const CHROME_LIFT: f32 = 0.25;

    pub fn new(a: &AppearanceSettings) -> Self {
        if a.window_background == WindowBackground::Opaque {
            return Self { opaque: true, terminal: 1.0, chrome: 1.0 };
        }
        let terminal = a.background_opacity;
        Self { opaque: false, terminal, chrome: terminal + (1.0 - terminal) * Self::CHROME_LIFT }
    }

    /// The terminal's base colour (the theme's terminal background), painted
    /// once under the background image and the grid.
    pub fn terminal(self, color: Rgba) -> Hsla {
        redshell_ui::alpha(color, self.terminal)
    }

    /// A chrome surface: tab bar, sidebar or status bar.
    pub fn chrome(self, color: Rgba) -> Hsla {
        redshell_ui::alpha(color, self.chrome)
    }

    /// The window root, behind every surface: solid in an opaque window (so
    /// nothing unpainted shows), clear otherwise (so nothing stacks).
    pub fn window(self, color: Rgba) -> Hsla {
        redshell_ui::alpha(color, if self.opaque { 1.0 } else { 0.0 })
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(window_background: WindowBackground, background_opacity: f32) -> Surfaces {
        Surfaces::new(&AppearanceSettings { window_background, background_opacity, ..Default::default() })
    }

    const BASE: Rgba = Rgba::new(0.1, 0.2, 0.3, 1.0);

    #[test]
    fn opaque_window_ignores_background_opacity() {
        let s = surfaces(WindowBackground::Opaque, 0.4);
        assert_eq!(s.terminal(BASE).a, 1.0);
        assert_eq!(s.chrome(BASE).a, 1.0);
        assert_eq!(s.window(BASE).a, 1.0);
    }

    #[test]
    fn see_through_window_paints_each_surface_once() {
        for background in [WindowBackground::Transparent, WindowBackground::Blurred] {
            let s = surfaces(background, 0.6);
            assert!((s.terminal(BASE).a - 0.6).abs() < 1e-6);
            assert!((s.chrome(BASE).a - 0.7).abs() < 1e-6);
            assert_eq!(s.window(BASE).a, 0.0);
        }
    }

    #[test]
    fn chrome_is_never_less_opaque_than_the_terminal() {
        for opacity in [0.0, 0.3, 0.6, 1.0] {
            let s = surfaces(WindowBackground::Transparent, opacity);
            assert!(s.chrome(BASE).a >= s.terminal(BASE).a);
        }
        assert_eq!(surfaces(WindowBackground::Transparent, 1.0).chrome(BASE).a, 1.0);
    }

    /// The default shell profile, which leads the cached list.
    fn first_program(state: &AppState) -> String {
        state.all_profiles()[0].command.program.clone()
    }

    #[test]
    fn profile_cache_follows_settings_changes() {
        let home = tempfile::tempdir().unwrap();
        let mut state = AppState::load_from(AppPaths::rooted(home.path()));
        state.update_settings(|s| s.terminal.shell = Some("/opt/first-shell".into()));
        assert_eq!(first_program(&state), "/opt/first-shell");
        assert!(state.find_profile("shell:first-shell").is_some());

        // An edit of config.toml on disk is picked up by a reload.
        let path = state.paths.settings_file();
        let text = std::fs::read_to_string(&path).unwrap().replace("first-shell", "second-shell");
        std::fs::write(&path, text).unwrap();
        state.reload().unwrap();
        assert_eq!(first_program(&state), "/opt/second-shell");
        assert!(state.find_profile("shell:first-shell").is_none());
    }

    #[test]
    fn a_broken_config_is_never_overwritten() {
        let home = tempfile::tempdir().unwrap();
        let paths = AppPaths::rooted(home.path());
        let path = paths.settings_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mine = "# mine\n[appearance]\ntheme = \"nord\"\n";
        std::fs::write(&path, mine).unwrap();
        let mut state = AppState::load_from(paths);

        // A typo: the reload keeps the settings in use and reports where.
        let broken = "# mine\n[appearance]\ntheme = nord\n";
        std::fs::write(&path, broken).unwrap();
        let err = state.reload().unwrap_err();
        assert!(err.contains("line 3"), "{err}");
        assert_eq!(state.settings.appearance.theme, "nord");

        // Changes apply in memory only, and the user is told once.
        state.update_settings(|s| s.appearance.show_sidebar = false);
        state.update_settings(|s| s.appearance.show_status_bar = false);
        assert!(!state.settings.appearance.show_sidebar);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        assert!(state.take_save_failure().is_some());
        assert!(state.take_save_failure().is_none());

        // Fixed: the file is the truth again, and changes are saved into it.
        std::fs::write(&path, mine).unwrap();
        state.reload().unwrap();
        assert!(state.settings.appearance.show_sidebar);
        state.update_settings(|s| s.appearance.show_sidebar = false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{mine}show_sidebar = false\n"));
        assert!(!state.poll_changes(), "our own write is not an outside edit");
    }

    #[test]
    fn a_change_reapplies_only_what_depends_on_it() {
        let old = Settings::default();
        let mut new = old.clone();
        assert_eq!(Reapply::between(&old, &new), Reapply::NOTHING);
        new.terminal.copy_on_select = !new.terminal.copy_on_select;
        assert_eq!(Reapply::between(&old, &new), Reapply::NOTHING);
        new.appearance.font_size += 1.0;
        assert_eq!(Reapply::between(&old, &new), Reapply { theme: true, ..Reapply::NOTHING });
        new.appearance.window_background = WindowBackground::Blurred;
        new.keybindings.insert("f2".into(), "tab.new".into());
        let all_but_updates = Reapply { update_checks: false, tunnels: false, servers: false, ..Reapply::EVERYTHING };
        assert_eq!(Reapply::between(&old, &new), all_but_updates);
    }

    #[test]
    fn theme_alpha_is_kept() {
        let s = surfaces(WindowBackground::Transparent, 0.5);
        assert!((s.terminal(BASE.with_alpha(0.5)).a - 0.25).abs() < 1e-6);
    }
}
