//! Default shell detection.

use crate::launch::{CommandSpec, LaunchKind, LaunchProfile, Launchable};
use crate::settings::TerminalSettings;

/// The user's login shell (or a sensible platform default).
pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if which::which(candidate).is_ok() {
                return candidate.to_owned();
            }
        }
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| if which::which("bash").is_ok() { "bash".into() } else { "/bin/sh".into() })
    }
}

/// The local shell described by the `[terminal]` settings.
#[derive(Debug, Clone)]
pub struct LocalShell {
    pub program: String,
    pub args: Vec<String>,
    pub settings: TerminalSettings,
}

impl LocalShell {
    pub fn from_settings(settings: &TerminalSettings) -> Self {
        let program = settings.shell.clone().filter(|s| !s.is_empty()).unwrap_or_else(default_shell);
        let mut args = settings.shell_args.clone();
        // Login shells read the user's profile, which is what people expect from a terminal.
        if args.is_empty() && cfg!(unix) && program.ends_with("sh") {
            args.push("-l".into());
        }
        Self { program, args, settings: settings.clone() }
    }

    fn short_name(&self) -> String {
        std::path::Path::new(&self.program)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.program.clone())
    }
}

impl Launchable for LocalShell {
    fn id(&self) -> String {
        format!("shell:{}", self.short_name())
    }
    fn name(&self) -> String {
        self.short_name()
    }
    fn kind(&self) -> LaunchKind {
        LaunchKind::Shell
    }
    fn description(&self) -> String {
        "Local shell".into()
    }
    fn command(&self) -> CommandSpec {
        let mut spec = CommandSpec::new(&self.program).args(self.args.clone());
        spec.cwd = self.settings.working_directory.clone().or_else(dirs::home_dir);
        spec.env = self.settings.env.clone();
        spec
    }
}

/// Convenience: the default local shell profile.
pub fn local_shell_profile(settings: &TerminalSettings) -> LaunchProfile {
    LocalShell::from_settings(settings).to_profile()
}
