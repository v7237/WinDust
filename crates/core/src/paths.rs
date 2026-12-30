use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Environment variable overriding the default `%LOCALAPPDATA%\WinDust` directory.
pub const WINDUST_HOME_ENV: &str = "WINDUST_HOME";

/// Resolved runtime directories for WinDust (`apps/`, `cache/`, `journal/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinDustPaths {
    pub home: PathBuf,
    pub apps: PathBuf,
    pub cache: PathBuf,
    pub journal: PathBuf,
}

impl WinDustPaths {
    /// Builds all standard subdirectories under an explicit root directory.
    #[must_use]
    pub fn from_home(home: PathBuf) -> Self {
        let apps = home.join("apps");
        let cache = home.join("cache");
        let journal = home.join("journal");
        Self {
            home,
            apps,
            cache,
            journal,
        }
    }

    /// Resolves WinDust directories from `WINDUST_HOME` (if set and non-empty),
    /// falling back to `%LOCALAPPDATA%\WinDust`.
    pub fn resolve() -> Result<Self, CoreError> {
        if let Some(custom) = env::var_os(WINDUST_HOME_ENV) {
            if !custom.is_empty() {
                return Ok(Self::from_home(PathBuf::from(custom)));
            }
        }

        if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
            if !local_app_data.is_empty() {
                return Ok(Self::from_home(
                    PathBuf::from(local_app_data).join("WinDust"),
                ));
            }
        }

        if let Some(user_profile) = env::var_os("USERPROFILE") {
            if !user_profile.is_empty() {
                return Ok(Self::from_home(
                    PathBuf::from(user_profile)
                        .join("AppData")
                        .join("Local")
                        .join("WinDust"),
                ));
            }
        }

        Err(CoreError::HomeResolution(
            "neither WINDUST_HOME, LOCALAPPDATA, nor USERPROFILE is set".to_owned(),
        ))
    }

    /// Ensures `home`, `apps`, `cache`, and `journal` directories exist on disk.
    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        fs::create_dir_all(&self.home)?;
        fs::create_dir_all(&self.apps)?;
        fs::create_dir_all(&self.cache)?;
        fs::create_dir_all(&self.journal)?;
        Ok(())
    }

    /// Managed installation directory for a given portable app ID.
    #[must_use]
    pub fn app_dir(&self, app_id: &str) -> PathBuf {
        self.apps.join(app_id)
    }

    /// Deterministic cached artifact path inside `cache/` keyed by app ID and SHA-256 prefix.
    #[must_use]
    pub fn cache_artifact_path(&self, app_id: &str, sha256: &str, extension: &str) -> PathBuf {
        let prefix_len = sha256.len().min(16);
        let prefix = sha256[..prefix_len].to_ascii_lowercase();
        let ext = if extension.starts_with('.') || extension.is_empty() {
            extension.to_owned()
        } else {
            format!(".{extension}")
        };
        self.cache.join(format!("{app_id}-{prefix}{ext}"))
    }

    /// Path to a specific journal session JSON file.
    #[must_use]
    pub fn session_file(&self, session_id: &str) -> PathBuf {
        self.journal.join(format!("{session_id}.json"))
    }

    /// Directory storing exact backups of preexisting user config files overwritten by app presets
    /// (`%LOCALAPPDATA%\WinDust\journal\backups\`).
    #[must_use]
    pub fn journal_backups_dir(&self) -> PathBuf {
        self.journal.join("backups")
    }

    /// Deterministic backup file path inside `journal/backups/` for an `AppPresetChange`.
    #[must_use]
    pub fn preset_backup_file(&self, session_id: &str, app_id: &str, file_name: &str) -> PathBuf {
        let safe_name: String = file_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.journal_backups_dir()
            .join(format!("{session_id}-{app_id}-{safe_name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_home_builds_expected_subdirectories() {
        let root = PathBuf::from(r"C:\Temp\WinDustTest");
        let paths = WinDustPaths::from_home(root.clone());
        assert_eq!(paths.home, root);
        assert_eq!(paths.apps, root.join("apps"));
        assert_eq!(paths.cache, root.join("cache"));
        assert_eq!(paths.journal, root.join("journal"));
        assert_eq!(paths.app_dir("argus"), root.join("apps").join("argus"));
        assert_eq!(
            paths.cache_artifact_path("sniffnet", "ABCDEF01234567899999", ".zip"),
            root.join("cache").join("sniffnet-abcdef0123456789.zip")
        );
    }

    #[test]
    fn ensure_dirs_creates_all_subdirectories() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = WinDustPaths::from_home(tmp.path().join("windust_home"));
        paths.ensure_dirs().unwrap();
        assert!(paths.home.is_dir());
        assert!(paths.apps.is_dir());
        assert!(paths.cache.is_dir());
        assert!(paths.journal.is_dir());
    }
}
