//! Declarative plugins: a directory with a `plugin.toml`.
//!
//! ```toml
//! id = "hello"
//! name = "Hello"
//! version = "0.1.0"
//! description = "Example plugin"
//!
//! [[commands]]
//! id = "greet"
//! title = "Say hello"
//! send_text = "echo hello from a plugin\n"
//!
//! [[profiles]]
//! id = "htop"
//! name = "htop"
//! command = "htop"
//!
//! [[themes]]
//! file = "theme.css"          # tweakcn export or RedShell TOML
//!
//! [[snippets]]
//! name = "git log graph"
//! text = "git log --oneline --graph --all"
//!
//! [hook]                       # optional long-running process
//! command = "python3"
//! args = ["hook.py"]
//! ```
//!
//! A hook process receives one JSON [`AppEvent`] or command invocation per
//! line on stdin and may print JSON [`PluginAction`]s, one per line, on
//! stdout at any time. Any language works.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use crossbeam_channel::{Sender, TrySendError, bounded};
use redshell_core::{AppEvent, CommandSpec, LaunchKind, LaunchProfile};
use redshell_theme::ThemeRegistry;
use serde::{Deserialize, Serialize};

use crate::api::{Plugin, PluginAction, PluginContext, PluginInfo};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CommandEntry {
    pub id: String,
    pub title: String,
    /// Text typed into the active terminal.
    pub send_text: Option<String>,
    /// Opens a new tab running this program.
    pub open: Option<Vec<String>>,
    /// Opens a registered profile by id.
    pub open_profile: Option<String>,
    pub notify: Option<String>,
    pub set_theme: Option<String>,
    /// Forward to the hook process.
    pub hook: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ProfileEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ThemeEntry {
    pub file: PathBuf,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SnippetEntry {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct HookEntry {
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Manifest {
    #[serde(flatten)]
    pub info: PluginInfo,
    pub commands: Vec<CommandEntry>,
    pub profiles: Vec<ProfileEntry>,
    pub themes: Vec<ThemeEntry>,
    pub snippets: Vec<SnippetEntry>,
    pub hook: Option<HookEntry>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HookMessage<'a> {
    Event { event: &'a AppEvent },
    Command { command: &'a str },
}

struct HookProcess {
    child: Child,
    /// Lines for the stdin writer thread. Writing to the pipe directly could
    /// block the UI thread forever once a hook stops reading its input.
    input: Option<Sender<String>>,
    /// Set while events are being dropped, so the warning is logged once.
    stalled: bool,
}

/// Events buffered for a hook that is slow to read them.
const HOOK_QUEUE: usize = 1024;

impl HookProcess {
    fn spawn(
        dir: &Path,
        entry: &HookEntry,
        plugin_id: &str,
        actions: Sender<(String, PluginAction)>,
    ) -> anyhow::Result<Self> {
        let mut command = Command::new(&entry.command);
        command
            .args(&entry.args)
            .current_dir(dir)
            .env("REDSHELL_PLUGIN_ID", plugin_id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            // RedShell is a GUI app; don't flash a console window per hook.
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let id = plugin_id.to_owned();
        std::thread::Builder::new().name(format!("plugin-{id}")).spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<PluginAction>(line) {
                    Ok(action) => {
                        if actions.send((id.clone(), action)).is_err() {
                            break;
                        }
                    }
                    Err(err) => log::warn!("plugin {id}: invalid action `{line}`: {err}"),
                }
            }
        })?;
        let (input, lines) = bounded::<String>(HOOK_QUEUE);
        std::thread::Builder::new().name(format!("plugin-{plugin_id}-stdin")).spawn(move || {
            let mut stdin: ChildStdin = stdin;
            for line in lines {
                if writeln!(stdin, "{line}").and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { child, input: Some(input), stalled: false })
    }

    fn send(&mut self, msg: &HookMessage<'_>) {
        let Some(input) = &self.input else { return };
        let Ok(line) = serde_json::to_string(msg) else { return };
        match input.try_send(line) {
            Ok(()) => self.stalled = false,
            Err(TrySendError::Full(_)) => {
                if !std::mem::replace(&mut self.stalled, true) {
                    log::warn!("plugin hook is not reading its input; dropping events");
                }
            }
            Err(TrySendError::Disconnected(_)) => self.input = None,
        }
    }
}

impl Drop for HookProcess {
    fn drop(&mut self) {
        // Closing the queue ends the writer thread; killing the child unblocks
        // a write that is stuck on a full pipe.
        self.input = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A plugin defined by a `plugin.toml`.
pub struct ManifestPlugin {
    dir: PathBuf,
    manifest: Manifest,
    hook: Option<HookProcess>,
    actions: Option<Sender<(String, PluginAction)>>,
}

impl ManifestPlugin {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(dir.join("plugin.toml"))?;
        let mut manifest: Manifest = toml::from_str(&text)?;
        if manifest.info.id.is_empty() {
            manifest.info.id = dir.file_name().and_then(|n| n.to_str()).unwrap_or("plugin").to_owned();
        }
        if manifest.info.name.is_empty() {
            manifest.info.name = manifest.info.id.clone();
        }
        Ok(Self { dir: dir.to_owned(), manifest, hook: None, actions: None })
    }

    /// Channel through which hook-process actions are delivered.
    pub fn with_action_sink(mut self, sink: Sender<(String, PluginAction)>) -> Self {
        self.actions = Some(sink);
        self
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

impl Plugin for ManifestPlugin {
    fn info(&self) -> PluginInfo {
        self.manifest.info.clone()
    }

    fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()> {
        let m = &self.manifest;
        for c in &m.commands {
            ctx.command(&c.id, &c.title);
        }
        for p in &m.profiles {
            let mut command = CommandSpec::new(&p.command).args(p.args.clone());
            command.cwd = p.cwd.as_ref().map(|c| if c.is_absolute() { c.clone() } else { self.dir.join(c) });
            command.env = p.env.clone();
            ctx.profile(LaunchProfile {
                id: format!("plugin:{}:{}", m.info.id, p.id),
                name: if p.name.is_empty() { p.id.clone() } else { p.name.clone() },
                kind: LaunchKind::Plugin,
                description: if p.description.is_empty() { m.info.name.clone() } else { p.description.clone() },
                available: true,
                command,
            });
        }
        for t in &m.themes {
            let mut scratch = ThemeRegistry::default();
            match scratch.load_file(&self.dir.join(&t.file)) {
                Ok(_) => scratch.iter().cloned().for_each(|theme| ctx.theme(theme)),
                Err(err) => log::warn!("plugin {}: {err:#}", m.info.id),
            }
        }
        for s in &m.snippets {
            ctx.snippet(&s.name, &s.text);
        }
        if let (Some(hook), Some(sink)) = (&m.hook, &self.actions) {
            self.hook = Some(HookProcess::spawn(&self.dir, hook, &m.info.id, sink.clone())?);
        }
        Ok(())
    }

    fn on_event(&mut self, event: &AppEvent) -> Vec<PluginAction> {
        if let Some(hook) = self.hook.as_mut() {
            hook.send(&HookMessage::Event { event });
        }
        Vec::new()
    }

    fn run_command(&mut self, command: &str) -> anyhow::Result<Vec<PluginAction>> {
        let Some(entry) = self.manifest.commands.iter().find(|c| c.id == command).cloned() else {
            anyhow::bail!("unknown command `{command}`");
        };
        let mut actions = Vec::new();
        if let Some(text) = entry.send_text {
            actions.push(PluginAction::SendText { text });
        }
        if let Some(argv) = entry.open.filter(|a| !a.is_empty()) {
            actions.push(PluginAction::Open {
                profile: LaunchProfile {
                    id: format!("plugin:{}:{}", self.manifest.info.id, entry.id),
                    name: entry.title.clone(),
                    kind: LaunchKind::Plugin,
                    description: self.manifest.info.name.clone(),
                    available: true,
                    command: CommandSpec::new(&argv[0]).args(argv[1..].iter().cloned()),
                },
            });
        }
        if let Some(id) = entry.open_profile {
            actions.push(PluginAction::OpenProfile { id });
        }
        if let Some(text) = entry.notify {
            actions.push(PluginAction::Notify { text });
        }
        if let Some(theme) = entry.set_theme {
            actions.push(PluginAction::SetTheme { theme });
        }
        if entry.hook
            && let Some(hook) = self.hook.as_mut()
        {
            hook.send(&HookMessage::Command { command });
        }
        Ok(actions)
    }

    fn deactivate(&mut self) {
        self.hook = None;
    }
}
