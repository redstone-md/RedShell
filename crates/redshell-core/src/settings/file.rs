//! `config.toml` on disk.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::{DEFAULT_CONFIG_TEMPLATE, Settings, edit};

/// The user's `config.toml`: loads it and writes settings changes back into
/// it in place. While the last load failed the file is never written, so a
/// typo can't get the user's real settings overwritten with defaults.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    /// Why the last load failed.
    error: Option<String>,
}

impl SettingsFile {
    /// Loads `path`, writing the commented template when it doesn't exist.
    /// A file that can't be read or parsed gives the defaults, and
    /// [`Self::error`] says why.
    pub fn open(path: PathBuf) -> (Self, Settings) {
        let mut file = Self { path, error: None };
        let settings = file.reload().unwrap_or_default();
        (file, settings)
    }

    /// Reads the file again. A failure is returned and also kept in
    /// [`Self::error`] until a later load succeeds.
    pub fn reload(&mut self) -> Result<Settings, String> {
        let result = self.read();
        self.error = result.as_ref().err().cloned();
        result
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Why the last load failed. While set, nothing is written.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Writes the values that differ between `old` and `new` into the file,
    /// leaving everything else in it as it is (see [`edit::apply_changes`]).
    ///
    /// Refuses while the last load failed, and when the file on disk doesn't
    /// load any more (an edit the watcher hasn't picked up yet).
    pub fn save_changes(&self, old: &Settings, new: &Settings) -> anyhow::Result<()> {
        if let Some(error) = &self.error {
            anyhow::bail!("{error}");
        }
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err.into()),
        };
        self.parse(&text).map_err(anyhow::Error::msg)?;
        let edited = edit::apply_changes(&text, old, new, &Settings::default())?;
        if edited != text {
            write_atomic(&self.path, &edited)?;
        }
        Ok(())
    }

    fn read(&self) -> Result<Settings, String> {
        match fs::read_to_string(&self.path) {
            Ok(text) => self.parse(&text),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Some(parent) = self.path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&self.path, DEFAULT_CONFIG_TEMPLATE);
                Ok(Settings::default())
            }
            Err(err) => Err(format!("{}: {err}", self.path.display())),
        }
    }

    /// Parses the file's `text`. The error is one line:
    /// `<path>, line 2, column 9: <what is wrong>`.
    fn parse(&self, text: &str) -> Result<Settings, String> {
        Settings::from_toml(text).map_err(|err| {
            let path = self.path.display();
            let message = err.message().trim();
            match err.span().and_then(|span| text.get(..span.start)) {
                Some(before) => {
                    let line = before.matches('\n').count() + 1;
                    let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
                    format!("{path}, line {line}, column {column}: {message}")
                }
                None => format!("{path}: {message}"),
            }
        })
    }
}

/// Replaces `path` with `text` through a temporary file in the same folder
/// and a rename, so a crash never leaves half a file behind (and the watcher
/// never reads one). A symlinked config, as dotfiles setups use, is written
/// through to its target instead of being replaced by a plain file, and the
/// file keeps its permissions (a `chmod 600` config stays private).
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let permissions = fs::metadata(&target).map(|m| m.permissions()).ok();
    let mut tmp = target.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let written = fs::File::create(&tmp).and_then(|mut file| {
        // Before the text goes in, so it is never readable by more users.
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let result = written.and_then(|()| fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "# my settings\n[appearance]\ntheme = \"nord\" # the one\n";

    fn changed(f: impl FnOnce(&mut Settings)) -> Settings {
        let mut settings = Settings::from_toml(MINE).unwrap();
        f(&mut settings);
        settings
    }

    #[test]
    fn first_start_writes_the_template() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        let (file, settings) = SettingsFile::open(path.clone());
        assert!(file.error().is_none());
        assert_eq!(settings, Settings::default());
        assert_eq!(fs::read_to_string(path).unwrap(), DEFAULT_CONFIG_TEMPLATE);
    }

    #[test]
    fn a_broken_file_is_never_written() {
        // A TOML syntax error, and valid TOML that isn't valid settings.
        let cases = [
            ("[appearance]\ntheme = nord\n", "line 2, column 9: "),
            ("[appearance]\ncursor_style = \"blok\"\n", "line 2, column 16: unknown variant `blok`"),
        ];
        for (text, location) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, text).unwrap();
            let (file, settings) = SettingsFile::open(path.clone());
            let error = file.error().expect("the error is reported");
            assert!(error.contains(&format!("config.toml, {location}")), "{error}");
            assert!(!error.contains('\n'), "{error}");
            let new = changed(|s| s.appearance.show_sidebar = false);
            assert!(file.save_changes(&settings, &new).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text, "the file is untouched");
        }
    }

    #[test]
    fn a_file_broken_since_the_last_load_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, MINE).unwrap();
        let (file, settings) = SettingsFile::open(path.clone());
        fs::write(&path, "[appearance\n").unwrap();
        assert!(file.save_changes(&settings, &changed(|s| s.appearance.show_sidebar = false)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "[appearance\n");
    }

    #[test]
    fn changes_are_written_in_place_and_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, MINE).unwrap();
        let (file, settings) = SettingsFile::open(path.clone());
        file.save_changes(&settings, &changed(|s| s.appearance.show_sidebar = false)).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{MINE}show_sidebar = false\n"));
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["config.toml"], "no temp file left behind");
    }

    #[test]
    fn a_fixed_file_can_be_saved_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[appearance]\ntheme = nord\n").unwrap();
        let (mut file, _) = SettingsFile::open(path.clone());
        assert!(file.error().is_some());
        fs::write(&path, MINE).unwrap();
        let settings = file.reload().unwrap();
        assert!(file.error().is_none());
        file.save_changes(&settings, &changed(|s| s.appearance.theme = "dracula".into())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), MINE.replace("nord", "dracula"));
    }

    #[cfg(unix)]
    #[test]
    fn a_private_config_stays_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, MINE).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let (file, settings) = SettingsFile::open(path.clone());
        file.save_changes(&settings, &changed(|s| s.appearance.show_sidebar = false)).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_stays_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfiles.toml");
        let path = dir.path().join("config.toml");
        fs::write(&target, MINE).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let (file, settings) = SettingsFile::open(path.clone());
        file.save_changes(&settings, &changed(|s| s.appearance.show_sidebar = false)).unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert!(fs::read_to_string(&target).unwrap().ends_with("show_sidebar = false\n"));
    }
}
