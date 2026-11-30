//! The plugin API.

use redshell_core::{AppEvent, CommandDescriptor, LaunchProfile};
use redshell_theme::Theme;
use serde::{Deserialize, Serialize};

/// Metadata every plugin declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
}

/// Something a plugin asks the application to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PluginAction {
    /// Open a new tab running this profile.
    Open { profile: LaunchProfile },
    /// Open a tab for an already registered profile id.
    OpenProfile { id: String },
    /// Type text into the active terminal.
    SendText { text: String },
    /// Show a toast.
    Notify { text: String },
    /// Switch theme.
    SetTheme { theme: String },
    /// Run a built-in or plugin command by id.
    RunCommand { command: String },
}

/// A reusable piece of text (inserted via the palette).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

/// What plugins can contribute.
#[derive(Debug, Default, Clone)]
pub struct Contributions {
    pub commands: Vec<CommandDescriptor>,
    pub profiles: Vec<LaunchProfile>,
    pub themes: Vec<Theme>,
    pub snippets: Vec<Snippet>,
}

impl Contributions {
    pub(crate) fn append(&mut self, other: Contributions) {
        self.commands.extend(other.commands);
        self.profiles.extend(other.profiles);
        self.themes.extend(other.themes);
        self.snippets.extend(other.snippets);
    }
}

/// Handed to [`Plugin::activate`] for registering contributions.
pub struct PluginContext<'a> {
    pub(crate) plugin_id: &'a str,
    pub(crate) contributions: &'a mut Contributions,
}

impl PluginContext<'_> {
    /// Registers a palette command; its id is namespaced as `<plugin>.<id>`.
    pub fn command(&mut self, id: &str, title: &str) {
        let mut cmd = CommandDescriptor::new(&format!("{}.{id}", self.plugin_id), "Plugin", title);
        cmd.plugin = Some(self.plugin_id.to_owned());
        self.contributions.commands.push(cmd);
    }

    pub fn profile(&mut self, profile: LaunchProfile) {
        self.contributions.profiles.push(profile);
    }

    pub fn theme(&mut self, theme: Theme) {
        self.contributions.themes.push(theme);
    }

    pub fn snippet(&mut self, name: &str, text: &str) {
        self.contributions.snippets.push(Snippet { name: name.into(), text: text.into() });
    }

    pub fn plugin_id(&self) -> &str {
        self.plugin_id
    }
}

/// An in-process plugin. Built-in feature modules use the same trait.
pub trait Plugin: Send {
    fn info(&self) -> PluginInfo;

    /// Called once at load time.
    fn activate(&mut self, ctx: &mut PluginContext<'_>) -> anyhow::Result<()>;

    /// Application lifecycle events; may return actions.
    fn on_event(&mut self, _event: &AppEvent) -> Vec<PluginAction> {
        Vec::new()
    }

    /// One of this plugin's commands was invoked (`command` is without the
    /// plugin prefix).
    fn run_command(&mut self, _command: &str) -> anyhow::Result<Vec<PluginAction>> {
        Ok(Vec::new())
    }

    /// Called before unloading.
    fn deactivate(&mut self) {}
}
