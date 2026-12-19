//! Atomic JSON persistence for application settings (`settings.json`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voztra_protocol::Options;

use crate::atomic::write_json_pretty_atomic;
use crate::error::{Result, StorageError};

pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_LOCALE: &str = "pt-BR";

/// User theme preference persisted across sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

/// Application settings stored atomically in `settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub version: u32,
    pub theme: ThemePreference,
    pub locale: String,
    pub auto_updates: bool,
    pub default_options: Options,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_SCHEMA_VERSION,
            theme: ThemePreference::System,
            locale: DEFAULT_LOCALE.to_string(),
            auto_updates: true,
            default_options: Options::default(),
        }
    }
}

/// Store managing atomic reads and writes for `settings.json`.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
    settings: AppSettings,
}

impl SettingsStore {
    /// Opens `settings.json`, returning defaults if missing.
    /// Corrupt files fail cleanly without modifying the original file.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let settings = if path.exists() {
            let raw = fs::read_to_string(&path)?;
            serde_json::from_str::<AppSettings>(&raw).map_err(|err| {
                StorageError::CorruptData {
                    path: path.clone(),
                    message: err.to_string(),
                }
            })?
        } else {
            AppSettings::default()
        };
        Ok(Self { path, settings })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    /// Replaces settings and saves atomically.
    pub fn set(&mut self, settings: AppSettings) -> Result<()> {
        self.settings = settings;
        self.save()
    }

    /// Mutates settings in place and saves atomically.
    pub fn update<F>(&mut self, f: F) -> Result<&AppSettings>
    where
        F: FnOnce(&mut AppSettings),
    {
        let mut next = self.settings.clone();
        f(&mut next);
        self.settings = next;
        self.save()?;
        Ok(&self.settings)
    }

    /// Atomically writes current settings to disk.
    pub fn save(&self) -> Result<()> {
        write_json_pretty_atomic(&self.path, &self.settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use voztra_protocol::ModelId;

    #[test]
    fn defaults_update_and_reload() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");

        let mut store = SettingsStore::open(&path).unwrap();
        assert_eq!(store.settings().theme, ThemePreference::System);
        assert_eq!(store.settings().locale, "pt-BR");
        assert!(store.settings().auto_updates);

        store
            .update(|s| {
                s.theme = ThemePreference::Dark;
                s.locale = "en-US".to_string();
                s.auto_updates = false;
                s.default_options.model = ModelId::Turbo;
                s.default_options.threads = 8;
            })
            .unwrap();

        let reloaded = SettingsStore::open(&path).unwrap();
        assert_eq!(reloaded.settings().theme, ThemePreference::Dark);
        assert_eq!(reloaded.settings().locale, "en-US");
        assert!(!reloaded.settings().auto_updates);
        assert_eq!(reloaded.settings().default_options.model, ModelId::Turbo);
        assert_eq!(reloaded.settings().default_options.threads, 8);
    }

    #[test]
    fn corrupt_settings_file_is_preserved() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "broken").unwrap();

        let err = SettingsStore::open(&path).unwrap_err();
        assert!(matches!(err, StorageError::CorruptData { .. }));
        assert_eq!(fs::read_to_string(&path).unwrap(), "broken");
    }
}
