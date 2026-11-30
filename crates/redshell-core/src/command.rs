//! Command registry.
//!
//! A command is a named, user-invocable operation (`tab.new`,
//! `session.search`, …). The UI owns the implementations; this registry only
//! holds metadata so the palette, keybinding layer and plugins share one list.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type CommandId = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub id: CommandId,
    pub title: String,
    pub category: String,
    /// Owning plugin id, `None` for built-ins.
    pub plugin: Option<String>,
}

impl CommandDescriptor {
    pub fn new(id: &str, category: &str, title: &str) -> Self {
        Self { id: id.into(), title: title.into(), category: category.into(), plugin: None }
    }

    pub fn label(&self) -> String {
        format!("{}: {}", self.category, self.title)
    }
}

#[derive(Debug, Default, Clone)]
pub struct CommandRegistry {
    commands: BTreeMap<CommandId, CommandDescriptor>,
}

impl CommandRegistry {
    pub fn register(&mut self, cmd: CommandDescriptor) {
        self.commands.insert(cmd.id.clone(), cmd);
    }

    pub fn get(&self, id: &str) -> Option<&CommandDescriptor> {
        self.commands.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &CommandDescriptor> {
        self.commands.values()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}
