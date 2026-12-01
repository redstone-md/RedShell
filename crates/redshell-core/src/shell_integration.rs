//! Automatic shell integration, the way VS Code does it: a supported shell
//! started with a plain command line is told to load RedShell's script
//! after the user's own startup files, so nobody has to edit a profile.
//!
//! * bash: `--init-file` with a wrapper that runs the user's startup files.
//! * zsh: `ZDOTDIR` pointed at wrappers that chain to the user's files.
//! * fish: `--init-command`, which runs after `config.fish`.
//! * PowerShell: `-NoExit -Command` dot-sourcing the script after the
//!   profile. The execution policy is respected: where scripts are disabled
//!   the shell starts without integration, like without its profile.
//!
//! A command line with other arguments (`bash -c …`, `pwsh -NoProfile`) is
//! left alone, as is any other program (cmd.exe, nu, ssh, …).
//!
//! The scripts are compiled in and written to the data directory on use.

use std::path::{Path, PathBuf};

use crate::launch::CommandSpec;

/// A shell RedShell can integrate with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
    /// `pwsh` or Windows PowerShell (`powershell.exe`).
    Pwsh,
}

/// Files of one shell's integration, relative to the integration folder.
type Files = &'static [(&'static str, &'static str)];

const BASH: Files = &[
    ("redshell.bash", include_str!("../../../shell-integration/redshell.bash")),
    ("bash-init.bash", include_str!("../../../shell-integration/bash-init.bash")),
];
const ZSH: Files = &[
    ("redshell.zsh", include_str!("../../../shell-integration/redshell.zsh")),
    ("zsh/.zshenv", include_str!("../../../shell-integration/zsh/.zshenv")),
    ("zsh/.zprofile", include_str!("../../../shell-integration/zsh/.zprofile")),
    ("zsh/.zshrc", include_str!("../../../shell-integration/zsh/.zshrc")),
];
const FISH: Files = &[("redshell.fish", include_str!("../../../shell-integration/redshell.fish"))];
const POWERSHELL: Files = &[("redshell.ps1", include_str!("../../../shell-integration/redshell.ps1"))];

impl Shell {
    /// Recognises a shell by its executable path. On Windows only Git Bash,
    /// MSYS2 and Cygwin count as bash: the other `bash.exe` files (in the
    /// system folder, in WindowsApps) launch WSL, whose bash cannot read a
    /// Windows path and would silently lose the user's bashrc.
    fn detect(program: &str) -> Option<Self> {
        let normalized = program.replace('\\', "/").to_ascii_lowercase();
        let name = normalized.rsplit('/').next().unwrap_or_default();
        let stem = name.strip_suffix(".exe").unwrap_or(name);
        let windows_build = stem != name;
        match stem {
            "bash" if windows_build && !["/git/", "/msys", "/cygwin"].iter().any(|d| normalized.contains(d)) => None,
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            "pwsh" | "powershell" => Some(Self::Pwsh),
            _ => None,
        }
    }

    fn files(self) -> Files {
        match self {
            Self::Bash => BASH,
            Self::Zsh => ZSH,
            Self::Fish => FISH,
            Self::Pwsh => POWERSHELL,
        }
    }

    /// Arguments that keep the shell an ordinary interactive (login) shell,
    /// so injecting cannot conflict with what the user asked for.
    fn allows(self, arg: &str) -> bool {
        match self {
            Self::Bash => matches!(arg, "-l" | "--login" | "-i"),
            Self::Zsh | Self::Fish => matches!(arg, "-l" | "--login" | "-i" | "--interactive"),
            Self::Pwsh => ["-nologo", "-nol", "-login", "-l"].contains(&arg.to_ascii_lowercase().as_str()),
        }
    }

    /// The command line changes that load the integration from `dir`, or
    /// `None` when `args` ask for something else. `user_zdotdir` is the
    /// `ZDOTDIR` the shell would otherwise get.
    fn injection(self, args: &[String], dir: &Path, user_zdotdir: Option<&str>) -> Option<Injection> {
        if !args.iter().all(|a| self.allows(a)) {
            return None;
        }
        let path = |file: &str| dir.join(file).display().to_string();
        let mut out = Injection { args: args.to_vec(), env: Vec::new() };
        match self {
            Self::Bash => {
                let login = args.iter().any(|a| a == "-l" || a == "--login");
                out.args = vec!["--init-file".into(), path("bash-init.bash")];
                out.args.extend(args.iter().filter(|a| *a == "-i").cloned());
                if login {
                    out.env.push(("REDSHELL_SHELL_LOGIN", "1".into()));
                }
            }
            Self::Zsh => {
                out.env.push(("ZDOTDIR", path("zsh")));
                if let Some(user) = user_zdotdir {
                    out.env.push(("REDSHELL_USER_ZDOTDIR", user.to_owned()));
                }
            }
            Self::Fish => {
                let script = path("redshell.fish").replace('\\', r"\\").replace('\'', r"\'");
                out.args.extend(["--init-command".into(), format!("source '{script}'")]);
            }
            Self::Pwsh => {
                let script = path("redshell.ps1").replace('\'', "''");
                out.args.extend(["-NoExit".into(), "-Command".into(), format!("try {{ . '{script}' }} catch {{}}")]);
            }
        }
        Some(out)
    }
}

/// What to change in a shell's command line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Injection {
    /// Replaces the shell's arguments.
    args: Vec<String>,
    /// Added to its environment.
    env: Vec<(&'static str, String)>,
}

/// Rewrites shell command lines to load RedShell's integration scripts,
/// which it keeps in `<data dir>/shell-integration`.
#[derive(Debug, Clone)]
pub struct ShellIntegration {
    dir: PathBuf,
}

impl ShellIntegration {
    pub fn new(data_dir: &Path) -> Self {
        Self { dir: data_dir.join("shell-integration") }
    }

    /// Makes `spec` load the integration when it starts a supported shell
    /// with no conflicting arguments; anything else is left untouched. On
    /// error (the scripts cannot be written) `spec` is unchanged too.
    pub fn apply(&self, spec: &mut CommandSpec) -> std::io::Result<()> {
        let program = which::which(&spec.program).map_or_else(|_| spec.program.clone(), |p| p.display().to_string());
        let Some(shell) = Shell::detect(&program) else { return Ok(()) };
        let user_zdotdir = spec.env.get("ZDOTDIR").cloned().or_else(|| std::env::var("ZDOTDIR").ok());
        let Some(injection) = shell.injection(&spec.args, &self.dir, user_zdotdir.as_deref()) else { return Ok(()) };
        self.install(shell.files())?;
        spec.args = injection.args;
        spec.env.extend(injection.env.into_iter().map(|(k, v)| (k.to_owned(), v)));
        Ok(())
    }

    /// Writes `files` unless they are already up to date.
    fn install(&self, files: Files) -> std::io::Result<()> {
        for (name, content) in files {
            let path = self.dir.join(name);
            if std::fs::read(&path).is_ok_and(|old| old == content.as_bytes()) {
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, content)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn dir() -> PathBuf {
        PathBuf::from("/data/shell-integration")
    }

    /// `file` inside `dir`, with the platform's separator, as the
    /// injection writes it.
    fn within(dir: &Path, file: &str) -> String {
        dir.join(file).display().to_string()
    }

    #[test]
    fn detects_shells_by_executable() {
        assert_eq!(Shell::detect("/bin/bash"), Some(Shell::Bash));
        assert_eq!(Shell::detect(r"C:\Program Files\Git\bin\bash.exe"), Some(Shell::Bash));
        assert_eq!(Shell::detect(r"C:\msys64\usr\bin\bash.exe"), Some(Shell::Bash));
        assert_eq!(Shell::detect(r"C:\Windows\System32\bash.exe"), None, "the WSL launcher");
        assert_eq!(Shell::detect(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe"), None);
        assert_eq!(Shell::detect("bash.exe"), None, "an unresolved Windows bash");
        assert_eq!(Shell::detect("/usr/local/bin/zsh"), Some(Shell::Zsh));
        assert_eq!(Shell::detect("fish"), Some(Shell::Fish));
        assert_eq!(Shell::detect(r"C:\Program Files\PowerShell\7\pwsh.exe"), Some(Shell::Pwsh));
        assert_eq!(Shell::detect("POWERSHELL.EXE"), Some(Shell::Pwsh));
        for other in ["cmd.exe", "nu", "wsl.exe", "ssh", "/bin/sh"] {
            assert_eq!(Shell::detect(other), None, "{other}");
        }
    }

    #[test]
    fn bash_login_shells_run_the_profile_from_the_wrapper() {
        let init = within(&dir(), "bash-init.bash");
        let i = Shell::Bash.injection(&args(&["-l"]), &dir(), None).unwrap();
        assert_eq!(i.args, ["--init-file", init.as_str()]);
        assert_eq!(i.env, [("REDSHELL_SHELL_LOGIN", "1".to_owned())]);
        let i = Shell::Bash.injection(&args(&["-i"]), &dir(), None).unwrap();
        assert_eq!(i.args, ["--init-file", init.as_str(), "-i"]);
        assert!(i.env.is_empty());
    }

    #[test]
    fn zsh_gets_a_zdotdir_that_chains_to_the_users() {
        let i = Shell::Zsh.injection(&args(&["-l"]), &dir(), Some("/home/u/.config/zsh")).unwrap();
        assert_eq!(i.args, ["-l"]);
        assert_eq!(
            i.env,
            [("ZDOTDIR", within(&dir(), "zsh")), ("REDSHELL_USER_ZDOTDIR", "/home/u/.config/zsh".to_owned())]
        );
        assert_eq!(Shell::Zsh.injection(&[], &dir(), None).unwrap().env.len(), 1);
    }

    #[test]
    fn fish_sources_the_script_after_its_config() {
        let i = Shell::Fish.injection(&args(&["-l"]), Path::new("/it's"), None).unwrap();
        let expected = if cfg!(windows) { r"source '/it\'s\\redshell.fish'" } else { r"source '/it\'s/redshell.fish'" };
        assert_eq!(i.args, ["-l", "--init-command", expected]);
    }

    #[test]
    fn powershell_keeps_its_profile_and_flags() {
        let i = Shell::Pwsh.injection(&args(&["-NoLogo"]), Path::new("/O'Neil"), None).unwrap();
        let expected = if cfg!(windows) {
            r"try { . '/O''Neil\redshell.ps1' } catch {}"
        } else {
            "try { . '/O''Neil/redshell.ps1' } catch {}"
        };
        assert_eq!(i.args, ["-NoLogo", "-NoExit", "-Command", expected]);
        assert!(i.env.is_empty());
    }

    #[test]
    fn other_arguments_are_left_alone() {
        assert_eq!(Shell::Bash.injection(&args(&["-c", "make"]), &dir(), None), None);
        assert_eq!(Shell::Bash.injection(&args(&["--norc"]), &dir(), None), None);
        assert_eq!(Shell::Zsh.injection(&args(&["-f"]), &dir(), None), None);
        assert_eq!(Shell::Pwsh.injection(&args(&["-NoProfile"]), &dir(), None), None);
        assert_eq!(Shell::Pwsh.injection(&args(&["-File", "x.ps1"]), &dir(), None), None);
    }

    /// The macOS data folder has a space in it, and a user's `.zshenv` may
    /// turn on word splitting before the wrappers' later lines run.
    #[cfg(unix)]
    #[test]
    fn zsh_wrappers_survive_spaces_and_word_splitting() {
        if which::which("zsh").is_err() {
            return;
        }
        let data = tempfile::Builder::new().prefix("Application Support").tempdir().unwrap();
        let user = data.path().join("my zdotdir");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join(".zshenv"), "setopt sh_word_split\n").unwrap();
        std::fs::write(user.join(".zshrc"), "user_rc=1\n").unwrap();
        let mut spec = CommandSpec::new("zsh").arg("-i");
        spec.env.insert("ZDOTDIR".into(), user.display().to_string());
        ShellIntegration::new(data.path()).apply(&mut spec).unwrap();
        let out = std::process::Command::new(&spec.program)
            .args(&spec.args)
            .args(["-c", "print -r -- loaded=$__redshell_loaded rc=$user_rc"])
            .envs(&spec.env)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("loaded=1 rc=1"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn apply_writes_the_scripts_and_rewrites_the_command() {
        let data = tempfile::tempdir().unwrap();
        let integration = ShellIntegration::new(data.path());
        let mut spec = CommandSpec::new("/no/such/bin/zsh").arg("-l");
        integration.apply(&mut spec).unwrap();
        assert!(data.path().join("shell-integration/zsh/.zshrc").is_file());
        assert!(data.path().join("shell-integration/redshell.zsh").is_file());
        assert!(spec.env.contains_key("ZDOTDIR"));

        let mut cmd = CommandSpec::new("cmd.exe");
        integration.apply(&mut cmd).unwrap();
        assert_eq!(cmd, CommandSpec::new("cmd.exe"));
    }
}
