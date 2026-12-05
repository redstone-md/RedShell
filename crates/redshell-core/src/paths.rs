//! Platform aware locations of RedShell's files.

use std::path::{Path, PathBuf};

/// All on-disk locations used by RedShell, resolved once at startup.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl AppPaths {
    const APP: &'static str = "redshell";

    /// Resolves the standard directories. `REDSHELL_HOME` overrides both
    /// (handy for portable installs and tests).
    pub fn discover() -> Self {
        if let Some(home) = std::env::var_os("REDSHELL_HOME") {
            return Self::rooted(PathBuf::from(home));
        }
        let config_dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(Self::APP);
        let data_dir = dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join(Self::APP);
        Self { config_dir, data_dir }
    }

    /// Puts everything below one root directory.
    pub fn rooted(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self { config_dir: root.join("config"), data_dir: root.join("data") }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }
    pub fn plugins_dir(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }
    pub fn history_db(&self) -> PathBuf {
        self.data_dir.join("history.sqlite3")
    }
    /// What the update check remembers (last check, skipped version).
    pub fn update_state_file(&self) -> PathBuf {
        self.data_dir.join("update.json")
    }
    /// Where a panic is written before the app aborts (see `redshell-app`'s `crash`).
    pub fn crash_log(&self) -> PathBuf {
        self.data_dir.join("crash.log")
    }
    pub fn exports_dir(&self) -> PathBuf {
        self.data_dir.join("exports")
    }

    /// Creates every directory that RedShell writes into.
    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in
            [self.config_dir.clone(), self.data_dir.clone(), self.themes_dir(), self.plugins_dir(), self.exports_dir()]
        {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}
