//! # redshell-agents
//!
//! AI coding agents are terminal programs, so RedShell treats them as
//! first-class launch profiles: detected on `PATH`, started in the current
//! tab's directory, recorded and searchable like any other session.
//! Users add their own agents in `[[agents.custom]]`.

use std::path::{Path, PathBuf};

use redshell_core::settings::AgentSettings;
use redshell_core::{CommandSpec, LaunchKind, LaunchProfile, LaunchProvider, Launchable};

/// Static description of a known agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentSpec {
    pub id: &'static str,
    pub name: &'static str,
    /// Executable names tried in order.
    pub binaries: &'static [&'static str],
    pub description: &'static str,
    pub install_hint: &'static str,
}

/// Agents RedShell knows out of the box.
pub const KNOWN_AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: "claude",
        name: "Claude Code",
        binaries: &["claude"],
        description: "Anthropic's agentic coding tool",
        install_hint: "npm install -g @anthropic-ai/claude-code",
    },
    AgentSpec {
        id: "codex",
        name: "Codex CLI",
        binaries: &["codex"],
        description: "OpenAI's coding agent for the terminal",
        install_hint: "npm install -g @openai/codex",
    },
    AgentSpec {
        id: "gemini",
        name: "Gemini CLI",
        binaries: &["gemini"],
        description: "Google's open-source AI agent",
        install_hint: "npm install -g @google/gemini-cli",
    },
    AgentSpec {
        id: "copilot",
        name: "GitHub Copilot CLI",
        binaries: &["copilot"],
        description: "GitHub Copilot in the terminal",
        install_hint: "npm install -g @github/copilot",
    },
    AgentSpec {
        id: "opencode",
        name: "opencode",
        binaries: &["opencode"],
        description: "Open-source terminal coding agent",
        install_hint: "npm install -g opencode-ai",
    },
    AgentSpec {
        id: "aider",
        name: "Aider",
        binaries: &["aider"],
        description: "AI pair programming in your terminal",
        install_hint: "python -m pip install aider-install && aider-install",
    },
    AgentSpec {
        id: "cursor-agent",
        name: "Cursor Agent",
        binaries: &["cursor-agent"],
        description: "Cursor's agent CLI",
        install_hint: "curl https://cursor.com/install -fsS | bash",
    },
    AgentSpec {
        id: "qwen",
        name: "Qwen Code",
        binaries: &["qwen"],
        description: "Qwen's coding agent CLI",
        install_hint: "npm install -g @qwen-code/qwen-code",
    },
    AgentSpec {
        id: "goose",
        name: "Goose",
        binaries: &["goose"],
        description: "Block's open-source on-machine agent",
        install_hint: "see block.github.io/goose",
    },
    AgentSpec {
        id: "crush",
        name: "Crush",
        binaries: &["crush"],
        description: "Charm's glamorous coding agent",
        install_hint: "brew install charmbracelet/tap/crush",
    },
];

/// A runnable agent (built-in or custom).
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub install_hint: Option<String>,
    /// Resolved executable, `None` when not installed.
    pub executable: Option<PathBuf>,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
}

impl Agent {
    /// Same agent, started in `cwd`.
    pub fn in_dir(&self, cwd: impl AsRef<Path>) -> Self {
        Self { cwd: Some(cwd.as_ref().to_owned()), ..self.clone() }
    }
}

impl Launchable for Agent {
    fn id(&self) -> String {
        format!("agent:{}", self.id)
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn kind(&self) -> LaunchKind {
        LaunchKind::Agent
    }
    fn description(&self) -> String {
        match (&self.executable, &self.install_hint) {
            (None, Some(hint)) => format!("Not installed — {hint}"),
            _ => self.description.clone(),
        }
    }
    fn available(&self) -> bool {
        self.executable.is_some()
    }
    fn command(&self) -> CommandSpec {
        let program = self.executable.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| self.program.clone());
        let mut spec = CommandSpec::new(program).args(self.args.clone());
        spec.cwd = self.cwd.clone();
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        spec
    }
}

/// Detects installed agents and merges user configuration.
pub struct AgentRegistry {
    agents: Vec<Agent>,
}

impl AgentRegistry {
    pub fn detect(settings: &AgentSettings) -> Self {
        Self::detect_with(settings, |bin| which::which(bin).ok())
    }

    /// Detection with an injectable lookup (tests, sandboxes).
    pub fn detect_with(settings: &AgentSettings, lookup: impl Fn(&str) -> Option<PathBuf>) -> Self {
        let mut agents: Vec<Agent> = KNOWN_AGENTS
            .iter()
            .map(|spec| {
                let executable = spec.binaries.iter().find_map(|b| lookup(b));
                Agent {
                    id: spec.id.into(),
                    name: spec.name.into(),
                    description: spec.description.into(),
                    install_hint: Some(spec.install_hint.into()),
                    executable,
                    program: spec.binaries[0].into(),
                    args: settings.args.get(spec.id).cloned().unwrap_or_default(),
                    env: Vec::new(),
                    cwd: None,
                }
            })
            .filter(|a| !settings.hide_missing || a.executable.is_some())
            .collect();
        for custom in &settings.custom {
            agents.retain(|a| a.id != custom.id);
            agents.push(Agent {
                id: custom.id.clone(),
                name: custom.name.clone(),
                description: custom.description.clone().unwrap_or_else(|| "Custom agent".into()),
                install_hint: None,
                executable: lookup(&custom.command).or_else(|| Some(PathBuf::from(&custom.command))),
                program: custom.command.clone(),
                args: custom.args.clone(),
                env: custom.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                cwd: None,
            });
        }
        // Installed first, then alphabetical.
        agents.sort_by(|a, b| b.executable.is_some().cmp(&a.executable.is_some()).then(a.name.cmp(&b.name)));
        Self { agents }
    }

    pub fn agents(&self) -> &[Agent] {
        &self.agents
    }

    pub fn get(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == id)
    }
}

impl LaunchProvider for AgentRegistry {
    fn provider_name(&self) -> &str {
        "agents"
    }
    fn profiles(&self) -> Vec<LaunchProfile> {
        self.agents.iter().map(Launchable::to_profile).collect()
    }
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::CustomAgent;

    use super::*;

    #[test]
    fn detection_and_custom() {
        let mut settings = AgentSettings::default();
        settings.args.insert("claude".into(), vec!["--continue".into()]);
        settings.custom.push(CustomAgent {
            id: "mine".into(),
            name: "Mine".into(),
            command: "mine".into(),
            ..Default::default()
        });
        let reg = AgentRegistry::detect_with(&settings, |b| (b == "claude").then(|| PathBuf::from("/usr/bin/claude")));
        let claude = reg.get("claude").unwrap();
        assert!(claude.available());
        assert_eq!(claude.in_dir("/tmp").command().args, ["--continue"]);
        assert_eq!(claude.in_dir("/tmp").command().cwd.unwrap(), PathBuf::from("/tmp"));
        assert!(!reg.get("codex").unwrap().available());
        assert!(reg.get("codex").unwrap().description().contains("npm install"));
        assert!(reg.get("mine").is_some());
        assert_eq!(reg.agents()[0].id, "claude", "installed agents sort first");
    }
}
