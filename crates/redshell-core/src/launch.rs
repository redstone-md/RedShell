//! What can be opened in a tab.
//!
//! Shells, SSH hosts, AI agents, tmux/screen sessions and plugin profiles all
//! boil down to "spawn this program in a PTY". [`Launchable`] is that shared
//! contract; [`LaunchProfile`] is the value type the UI works with.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Fully resolved description of a process to run inside a PTY.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

impl CommandSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self { program: program.into(), ..Default::default() }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Shell-like rendering, used for titles and logs.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(quote_arg)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// Category of a launchable, used for grouping and icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    #[default]
    Shell,
    Ssh,
    Agent,
    Multiplexer,
    Plugin,
}

impl LaunchKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shell => "Shell",
            Self::Ssh => "SSH",
            Self::Agent => "AI Agent",
            Self::Multiplexer => "Multiplexer",
            Self::Plugin => "Plugin",
        }
    }

    /// A single glyph that renders in every UI font.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Shell => "›",
            Self::Ssh => "⇄",
            Self::Agent => "✦",
            Self::Multiplexer => "▦",
            Self::Plugin => "◆",
        }
    }
}

/// Anything that can be opened in a new tab.
pub trait Launchable: Send + Sync {
    /// Stable id (`ssh:prod`, `agent:claude`, …).
    fn id(&self) -> String;
    fn name(&self) -> String;
    fn kind(&self) -> LaunchKind;
    fn description(&self) -> String {
        String::new()
    }
    /// `false` hides or greys out the entry (e.g. agent not installed).
    fn available(&self) -> bool {
        true
    }
    fn command(&self) -> CommandSpec;

    /// Snapshot into a value type.
    fn to_profile(&self) -> LaunchProfile {
        LaunchProfile {
            id: self.id(),
            name: self.name(),
            kind: self.kind(),
            description: self.description(),
            available: self.available(),
            command: self.command(),
        }
    }
}

/// Owned, cloneable, serialisable snapshot of a [`Launchable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LaunchProfile {
    pub id: String,
    pub name: String,
    pub kind: LaunchKind,
    pub description: String,
    pub available: bool,
    pub command: CommandSpec,
}

impl Launchable for LaunchProfile {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn kind(&self) -> LaunchKind {
        self.kind
    }
    fn description(&self) -> String {
        self.description.clone()
    }
    fn available(&self) -> bool {
        self.available
    }
    fn command(&self) -> CommandSpec {
        self.command.clone()
    }
    fn to_profile(&self) -> LaunchProfile {
        self.clone()
    }
}

/// Produces launchables. Each feature module (SSH, agents, multiplexers,
/// plugins) implements this, and the UI simply concatenates the providers.
pub trait LaunchProvider: Send + Sync {
    fn provider_name(&self) -> &str;
    fn profiles(&self) -> Vec<LaunchProfile>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_quotes() {
        let spec = CommandSpec::new("ssh").arg("-t").arg("host").arg("tmux new -A -s 'a b'");
        assert_eq!(spec.display(), r"ssh -t host 'tmux new -A -s '\''a b'\'''");
    }
}
