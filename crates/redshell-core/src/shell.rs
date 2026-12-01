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

/// `true` when `program` is a Windows `bash.exe` that starts bash inside
/// WSL, like the ones in the system folder and in WindowsApps. Only Git for
/// Windows, MSYS2 and Cygwin ship a Windows build of bash, so any other
/// `bash.exe`, a bare name included, is taken for the launcher.
pub fn is_wsl_launcher(program: &str) -> bool {
    let path = program.replace('\\', "/").to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    name == "bash.exe" && !["/git/", "/msys", "/cygwin"].iter().any(|d| path.contains(d))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_the_wsl_launcher_from_windows_builds_of_bash() {
        for launcher in [
            r"C:\Windows\System32\bash.exe",
            r"c:\windows\SysWOW64\BASH.EXE",
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe",
            "bash.exe",
        ] {
            assert!(is_wsl_launcher(launcher), "{launcher}");
        }
        for other in [r"C:\Program Files\Git\bin\bash.exe", r"C:\msys64\usr\bin\bash.exe", "/bin/bash", "wsl.exe"] {
            assert!(!is_wsl_launcher(other), "{other}");
        }
    }
}
