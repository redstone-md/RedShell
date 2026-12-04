//! What a new session runs: the profiles the server offers and how a
//! create request becomes a command line.

use std::path::{Path, PathBuf};

use redshell_agents::AgentRegistry;
use redshell_core::shell::LocalShell;
use redshell_core::shell_integration::ShellIntegration;
use redshell_core::{CommandSpec, Launchable as _, Settings};
use redshell_protocol::{CreateSessionRequest, Profile, SessionKind};
use redshell_remote::SshProvider;

/// Id of the default shell's profile.
pub const SHELL: &str = "shell";

/// A resolved request: the command and what it was started from.
#[derive(Debug, Clone)]
pub struct Launch {
    pub spec: CommandSpec,
    pub kind: SessionKind,
    pub profile: Option<String>,
    pub profile_name: Option<String>,
    /// Agent id for agent sessions.
    pub agent: Option<String>,
    pub command: Option<Vec<String>>,
    pub start_cwd: Option<String>,
    /// Title until the program sets one.
    pub title: String,
}

/// Everything a session can start from, on this server.
pub fn profiles(settings: &Settings) -> Vec<Profile> {
    let shell = LocalShell::from_settings(&settings.terminal);
    let mut out = vec![Profile {
        id: SHELL.into(),
        name: shell.name(),
        kind: SessionKind::Shell,
        description: shell.description(),
        available: true,
        group: None,
    }];
    for agent in AgentRegistry::detect(&settings.agents).agents() {
        out.push(Profile {
            id: format!("agent:{}", agent.id),
            name: agent.name.clone(),
            kind: SessionKind::Agent,
            description: agent.description(),
            available: agent.available(),
            group: None,
        });
    }
    for host in SshProvider::new(&settings.ssh).hosts() {
        out.push(Profile {
            id: format!("ssh:{}", host.host.name),
            name: host.name(),
            kind: SessionKind::Ssh,
            description: host.description(),
            available: host.available(),
            group: host.host.group.clone(),
        });
    }
    out
}

/// Turns a create request into a command. Errors are for the client.
pub fn resolve(req: &CreateSessionRequest, settings: &Settings, config_dir: &Path) -> Result<Launch, String> {
    let cwd = match req.cwd.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(cwd) => Some(folder(cwd)?),
        None => None,
    };
    let mut launch = match (&req.command, req.profile.as_deref()) {
        (Some(_), Some(_)) => return Err("give a profile or a command, not both".into()),
        (Some(argv), None) => {
            let (program, args) = argv.split_first().ok_or("the command is empty")?;
            Launch {
                spec: CommandSpec::new(program).args(args.iter().cloned()),
                kind: SessionKind::Command,
                profile: None,
                profile_name: None,
                agent: None,
                command: Some(argv.clone()),
                start_cwd: None,
                title: program.clone(),
            }
        }
        (None, None | Some(SHELL)) => {
            let shell = LocalShell::from_settings(&settings.terminal);
            let mut spec = shell.command();
            if settings.terminal.shell_integration
                && let Err(err) = ShellIntegration::new(config_dir).apply(&mut spec)
            {
                log::warn!("shell integration: {err}");
            }
            from_profile(SHELL, shell.name(), SessionKind::Shell, None, spec)
        }
        (None, Some(id)) => {
            if let Some(agent_id) = id.strip_prefix("agent:") {
                let registry = AgentRegistry::detect(&settings.agents);
                let agent = registry.get(agent_id).filter(|a| a.available()).ok_or("that agent is not installed")?;
                from_profile(id, agent.name.clone(), SessionKind::Agent, Some(agent_id.into()), agent.command())
            } else if let Some(host) = id.strip_prefix("ssh:") {
                let provider = SshProvider::new(&settings.ssh);
                let host = provider.find(host).ok_or("no such SSH host")?;
                from_profile(id, host.name(), SessionKind::Ssh, None, host.command())
            } else {
                return Err(format!("no profile {id:?}"));
            }
        }
    };
    let cwd = cwd
        .or_else(|| launch.spec.cwd.clone())
        .or_else(|| settings.terminal.working_directory.clone())
        .or_else(dirs::home_dir);
    launch.start_cwd = cwd.as_ref().map(|c| c.display().to_string());
    launch.spec.cwd = cwd;
    for (key, value) in &settings.terminal.env {
        launch.spec.env.entry(key.clone()).or_insert_with(|| value.clone());
    }
    Ok(launch)
}

fn from_profile(id: &str, name: String, kind: SessionKind, agent: Option<String>, spec: CommandSpec) -> Launch {
    Launch {
        spec,
        kind,
        profile: Some(id.into()),
        title: name.clone(),
        profile_name: Some(name),
        agent,
        command: None,
        start_cwd: None,
    }
}

/// An existing absolute folder (`~` is the server user's home).
pub fn folder(path: &str) -> Result<PathBuf, String> {
    let path = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            dirs::home_dir().ok_or("the server user has no home folder")?.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    };
    if !path.is_absolute() {
        return Err("the folder must be an absolute path".into());
    }
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_profiles_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::from_toml(
            "[ssh]\nimport_ssh_config = false\n[[ssh.hosts]]\nname = \"box\"\nhost = \"box.lan\"\ngroup = \"lab\"\n",
        )
        .unwrap();
        let cwd = dir.path().display().to_string();
        let req = CreateSessionRequest {
            command: Some(vec!["sh".into(), "-c".into(), "true".into()]),
            cwd: Some(cwd.clone()),
            ..Default::default()
        };
        let launch = resolve(&req, &settings, dir.path()).unwrap();
        assert_eq!((launch.kind, launch.spec.args.len()), (SessionKind::Command, 2));
        assert_eq!(launch.start_cwd.as_deref(), Some(cwd.as_str()));

        let ssh = resolve(
            &CreateSessionRequest { profile: Some("ssh:box".into()), ..Default::default() },
            &settings,
            dir.path(),
        )
        .unwrap();
        assert_eq!((ssh.kind, ssh.profile_name.as_deref()), (SessionKind::Ssh, Some("box")));
        assert!(ssh.spec.args.contains(&"box.lan".to_string()));
        assert!(profiles(&settings).iter().any(|p| p.id == "ssh:box" && p.group.as_deref() == Some("lab")));

        let bad = |req: CreateSessionRequest| resolve(&req, &settings, dir.path()).unwrap_err();
        bad(CreateSessionRequest { profile: Some("nope".into()), ..Default::default() });
        bad(CreateSessionRequest { command: Some(vec![]), ..Default::default() });
        assert!(bad(CreateSessionRequest { cwd: Some("relative".into()), ..Default::default() }).contains("absolute"));
    }
}
