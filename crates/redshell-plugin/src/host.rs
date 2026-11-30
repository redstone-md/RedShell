//! Loads plugins and routes events, commands and actions.

use std::path::Path;

use crossbeam_channel::{Receiver, Sender, unbounded};
use redshell_core::AppEvent;

use crate::api::{Contributions, Plugin, PluginAction, PluginContext, PluginInfo};
use crate::manifest::ManifestPlugin;

struct Loaded {
    info: PluginInfo,
    plugin: Box<dyn Plugin>,
}

/// Owns every loaded plugin.
pub struct PluginHost {
    plugins: Vec<Loaded>,
    contributions: Contributions,
    errors: Vec<String>,
    action_tx: Sender<(String, PluginAction)>,
    action_rx: Receiver<(String, PluginAction)>,
    disabled: Vec<String>,
}

impl PluginHost {
    pub fn new(disabled: Vec<String>) -> Self {
        let (action_tx, action_rx) = unbounded();
        Self {
            plugins: Vec::new(),
            contributions: Contributions::default(),
            errors: Vec::new(),
            action_tx,
            action_rx,
            disabled,
        }
    }

    /// Activates an in-process plugin.
    pub fn register(&mut self, mut plugin: Box<dyn Plugin>) {
        let info = plugin.info();
        if self.disabled.contains(&info.id) || self.plugins.iter().any(|p| p.info.id == info.id) {
            return;
        }
        // Contributions only count once activation succeeded; a plugin that
        // fails halfway must not leave orphaned commands behind.
        let mut contributions = Contributions::default();
        let mut ctx = PluginContext { plugin_id: &info.id, contributions: &mut contributions };
        match plugin.activate(&mut ctx) {
            Ok(()) => {
                self.contributions.append(contributions);
                self.plugins.push(Loaded { info, plugin });
            }
            Err(err) => self.errors.push(format!("{}: {err:#}", info.id)),
        }
    }

    /// Loads every `*/plugin.toml` below `dir`.
    pub fn load_dir(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut dirs: Vec<_> =
            entries.flatten().map(|e| e.path()).filter(|p| p.join("plugin.toml").is_file()).collect();
        dirs.sort();
        for path in dirs {
            match ManifestPlugin::load(&path) {
                Ok(p) => self.register(Box::new(p.with_action_sink(self.action_tx.clone()))),
                Err(err) => self.errors.push(format!("{}: {err:#}", path.display())),
            }
        }
    }

    pub fn contributions(&self) -> &Contributions {
        &self.contributions
    }

    pub fn plugins(&self) -> impl Iterator<Item = &PluginInfo> {
        self.plugins.iter().map(|p| &p.info)
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Broadcasts an event; returned actions are queued.
    pub fn emit(&mut self, event: &AppEvent) {
        for p in &mut self.plugins {
            for action in p.plugin.on_event(event) {
                let _ = self.action_tx.send((p.info.id.clone(), action));
            }
        }
    }

    /// Runs a namespaced command (`<plugin>.<command>`). Returns `false`
    /// when no plugin owns the id.
    pub fn run_command(&mut self, id: &str) -> bool {
        // Plugin ids may themselves contain dots (`com.example.git`), so pick
        // the longest plugin id that prefixes the command id.
        let Some(p) = self
            .plugins
            .iter_mut()
            .filter(|p| id.strip_prefix(p.info.id.as_str()).is_some_and(|rest| rest.len() > 1 && rest.starts_with('.')))
            .max_by_key(|p| p.info.id.len())
        else {
            return false;
        };
        let plugin_id = p.info.id.clone();
        let command = &id[plugin_id.len() + 1..];
        match p.plugin.run_command(command) {
            Ok(actions) => {
                for action in actions {
                    let _ = self.action_tx.send((plugin_id.to_owned(), action));
                }
            }
            Err(err) => self.errors.push(format!("{plugin_id}: {err:#}")),
        }
        true
    }

    /// Actions queued by plugins since the last call.
    pub fn drain_actions(&self) -> Vec<(String, PluginAction)> {
        self.action_rx.try_iter().collect()
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        for p in &mut self.plugins {
            p.plugin.deactivate();
        }
    }
}
