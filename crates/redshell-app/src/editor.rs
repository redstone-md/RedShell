//! Editing config.toml in a tab, and telling such a program apart from a
//! shell.
//!
//! The editor runs as a local program (`LaunchKind::Shell`, like a shell)
//! but is not one: it is not idle while it waits for keys, a split or a
//! duplicate of it opens a shell instead of a second editor on the same
//! file, and it is not reopened on the next start.

use std::path::Path;

use redshell_core::{CommandSpec, LaunchKind, LaunchProfile};

/// Programs that hand the file to the system instead of editing it in the
/// terminal; with one of these the file opens through the OS.
const SYSTEM_OPENERS: [&str; 4] = ["notepad", "textedit", "xdg-open", "open"];

/// Whether `profile` runs an interactive shell, which is idle until a
/// program runs in it. Local shells are the only profiles with a `shell:`
/// id; other local programs (the config editor) count as running while
/// they live.
pub fn is_shell(profile: &LaunchProfile) -> bool {
    profile.kind == LaunchKind::Shell && profile.id.starts_with("shell:")
}

/// A tab running the terminal editor named by `editor` (the value of
/// `$VISUAL` / `$EDITOR`) on `path`. `None` when it is empty or names the
/// system's own editor or opener: the file then opens through the OS.
///
/// The value is split like a shell command line (`code --wait`,
/// `"C:\Program Files\Vim\vim.exe" -n`); an absolute path that `exists` as
/// a whole is taken as the program even with spaces in it, the way Windows
/// users set it.
pub fn editor_profile(editor: Option<&str>, path: &Path, exists: impl Fn(&Path) -> bool) -> Option<LaunchProfile> {
    let editor = editor?.trim();
    let whole = Path::new(editor);
    let mut parts = if whole.is_absolute() && exists(whole) {
        vec![editor.to_owned()]
    } else {
        split_command(editor, cfg!(windows))
    }
    .into_iter();
    let program = parts.next()?;
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
    if SYSTEM_OPENERS.contains(&name.strip_suffix(".exe").unwrap_or(&name)) {
        return None;
    }
    Some(LaunchProfile {
        id: "editor:config".into(),
        name: "config.toml".into(),
        kind: LaunchKind::Shell,
        description: "Editing configuration".into(),
        available: true,
        command: CommandSpec::new(program).args(parts).arg(path.display().to_string()),
    })
}

/// Splits a command line into words: whitespace separates them, and
/// single or double quotes keep spaces in one. Outside single quotes a
/// backslash escapes the next character, except on `windows`, where it
/// separates path components.
fn split_command(line: &str, windows: bool) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (q, '\\') if !windows && q != Some('\'') => {
                word.get_or_insert_default().extend(chars.next());
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing_exists(_: &Path) -> bool {
        false
    }

    #[test]
    fn config_opens_in_a_tab_only_with_a_terminal_editor() {
        let path = Path::new("/cfg/config.toml");
        let profile = editor_profile(Some("nvim -u NONE"), path, nothing_exists).unwrap();
        assert_eq!(profile.command.program, "nvim");
        assert_eq!(profile.command.args, ["-u", "NONE", "/cfg/config.toml"]);
        assert!(editor_profile(None, path, nothing_exists).is_none());
        assert!(editor_profile(Some("  "), path, nothing_exists).is_none());
        let full_path = if cfg!(windows) { r"C:\Windows\notepad.exe" } else { "/usr/bin/xdg-open" };
        for system in ["notepad", full_path, "xdg-open", "open -e", "TextEdit"] {
            assert!(editor_profile(Some(system), path, nothing_exists).is_none(), "{system}");
        }
    }

    #[test]
    fn an_existing_path_with_spaces_is_one_program() {
        let editor = if cfg!(windows) { r"C:\Program Files\Neovim\bin\nvim.exe" } else { "/opt/My Editor/bin/ed" };
        let profile = editor_profile(Some(editor), Path::new("/cfg/config.toml"), |p| p == Path::new(editor));
        assert_eq!(profile.unwrap().command.program, editor);
    }

    #[test]
    fn command_lines_split_like_a_shell() {
        assert_eq!(split_command("  code --wait ", false), ["code", "--wait"]);
        assert_eq!(split_command(r#""/opt/My Editor/ed" -n"#, false), ["/opt/My Editor/ed", "-n"]);
        assert_eq!(split_command(r"vim -c 'set ft=toml'", false), ["vim", "-c", "set ft=toml"]);
        assert_eq!(split_command(r"/opt/My\ Editor/ed", false), ["/opt/My Editor/ed"]);
        assert_eq!(split_command(r#"ed """#, false), ["ed", ""]);
    }

    #[test]
    fn windows_backslashes_stay_in_paths() {
        assert_eq!(
            split_command(r#""C:\Program Files\Vim\vim.exe" -n"#, true),
            [r"C:\Program Files\Vim\vim.exe", "-n"]
        );
        assert_eq!(split_command(r"C:\tools\nvim.exe", true), [r"C:\tools\nvim.exe"]);
    }

    #[test]
    fn only_local_shells_are_shells() {
        let shell = redshell_core::shell::local_shell_profile(&Default::default());
        assert!(is_shell(&shell));
        let editor = editor_profile(Some("nvim"), Path::new("/c.toml"), nothing_exists).unwrap();
        assert!(!is_shell(&editor));
        let agent = LaunchProfile { kind: LaunchKind::Agent, ..shell };
        assert!(!is_shell(&agent));
    }
}
