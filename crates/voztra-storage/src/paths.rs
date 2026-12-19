//! Data directory resolution, portable mode detection, and writability probing.
//!
//! Resolution priority:
//! 1. `VOZTRA_DATA_DIR` environment variable
//! 2. `TRANSCREVEDOR_DATA_DIR` environment variable (v1.5 compatibility)
//! 3. Portable mode: `<PORTABLE_EXECUTABLE_DIR>/data` or `<exe_dir>/data` when
//!    `<exe_dir>/.portable` exists
//! 4. Standard OS data directory: `<os_data_dir>/voztra`, discovering legacy
//!    `<os_data_dir>/transcrevedor` if present for automatic migration

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::{Result, StorageError};

pub const ENV_DATA_DIR: &str = "VOZTRA_DATA_DIR";
pub const ENV_LEGACY_DATA_DIR: &str = "TRANSCREVEDOR_DATA_DIR";
pub const ENV_PORTABLE_DIR: &str = "PORTABLE_EXECUTABLE_DIR";
pub const PORTABLE_MARKER: &str = ".portable";
pub const APP_DIR_NAME: &str = "voztra";
pub const LEGACY_APP_DIR_NAME: &str = "transcrevedor";

/// Resolved Voztra data directory layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    pub root: PathBuf,
    pub portable: bool,
    pub legacy_root: Option<PathBuf>,
}

impl DataPaths {
    /// Returns the path to the SQLite history database.
    pub fn history_db(&self) -> PathBuf {
        self.root.join("history.sqlite")
    }

    /// Returns the path to the v1.5 JSON history file (used for migration).
    pub fn legacy_history_v2(&self) -> PathBuf {
        self.root.join("history-v2.json")
    }

    /// Returns the path to the v1 JSON jobs file (used for migration).
    pub fn legacy_jobs(&self) -> PathBuf {
        self.root.join("jobs.json")
    }

    /// Returns the path to the persisted observations/benchmark store.
    pub fn observations_file(&self) -> PathBuf {
        self.root.join("observations.json")
    }

    /// Returns the path to the application settings JSON file.
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// Returns the path to the engine profiles JSON file.
    pub fn engines_file(&self) -> PathBuf {
        self.root.join("engines.json")
    }

    /// Returns the path to the single-instance lock file.
    pub fn lock_file(&self) -> PathBuf {
        self.root.join("voztra.lock")
    }

    /// Returns the directory for runtime external locale JSON files.
    pub fn locales_dir(&self) -> PathBuf {
        self.root.join("locales")
    }

    /// Returns legacy directory slice suitable for `HistoryStore::open_with_legacy`.
    pub fn legacy_dirs(&self) -> Vec<&Path> {
        self.legacy_root.as_deref().into_iter().collect()
    }
}

/// Resolves data paths using the current process environment, executable location,
/// and OS data directory.
pub fn resolve_data_paths() -> DataPaths {
    let os_data_dir = dirs::data_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let voztra_env = std::env::var_os(ENV_DATA_DIR);
    let legacy_env = std::env::var_os(ENV_LEGACY_DATA_DIR);
    let portable_env = std::env::var_os(ENV_PORTABLE_DIR);

    resolve_data_paths_with(
        os_data_dir.as_deref(),
        exe_dir.as_deref(),
        voztra_env.as_deref(),
        legacy_env.as_deref(),
        portable_env.as_deref(),
    )
}

/// Pure data path resolution helper for deterministic testing.
pub fn resolve_data_paths_with(
    os_data_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    voztra_data_dir: Option<&OsStr>,
    legacy_data_dir: Option<&OsStr>,
    portable_exe_dir: Option<&OsStr>,
) -> DataPaths {
    let legacy_root = os_data_dir
        .map(|d| d.join(LEGACY_APP_DIR_NAME))
        .filter(|p| p.exists());

    if let Some(dir) = non_empty_os(voztra_data_dir) {
        return DataPaths {
            root: resolve_path(dir),
            portable: false,
            legacy_root: None,
        };
    }

    if let Some(dir) = non_empty_os(legacy_data_dir) {
        return DataPaths {
            root: resolve_path(dir),
            portable: false,
            legacy_root: None,
        };
    }

    if let Some(dir) = non_empty_os(portable_exe_dir) {
        return DataPaths {
            root: resolve_path(dir).join("data"),
            portable: true,
            legacy_root: None,
        };
    }

    if let Some(exe) = exe_dir
        && exe.join(PORTABLE_MARKER).exists()
    {
        return DataPaths {
            root: exe.join("data"),
            portable: true,
            legacy_root: None,
        };
    }

    let root = match os_data_dir {
        Some(dir) => dir.join(APP_DIR_NAME),
        None => exe_dir
            .map(|dir| dir.join(APP_DIR_NAME))
            .unwrap_or_else(|| PathBuf::from(APP_DIR_NAME)),
    };

    let discovered_legacy = legacy_root.filter(|legacy| legacy != &root);

    DataPaths {
        root,
        portable: false,
        legacy_root: discovered_legacy,
    }
}

/// Ensures `dir` exists and is writable by exclusively creating and removing
/// `.voztra-write-<pid>`. Fails loudly on read-only media.
pub fn ensure_writable(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(|source| StorageError::NotWritable {
        path: dir.to_path_buf(),
        source,
    })?;

    let probe = dir.join(format!(".voztra-write-{}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|source| StorageError::NotWritable {
            path: dir.to_path_buf(),
            source,
        })?;
    drop(file);

    fs::remove_file(&probe).map_err(|source| StorageError::NotWritable {
        path: dir.to_path_buf(),
        source,
    })?;

    Ok(())
}

fn non_empty_os(value: Option<&OsStr>) -> Option<&OsStr> {
    value.filter(|v| !v.is_empty())
}

fn resolve_path(raw: &OsStr) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn respects_full_priority_order() {
        let tmp = TempDir::new().unwrap();
        let os_data = tmp.path().join("osdata");
        let exe_dir = tmp.path().join("exe");
        let voztra_env = tmp.path().join("voztra-env");
        let legacy_env = tmp.path().join("legacy-env");
        let portable_env = tmp.path().join("portable-env");
        fs::create_dir_all(&os_data).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();
        fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
        fs::create_dir_all(os_data.join(LEGACY_APP_DIR_NAME)).unwrap();

        // 1. VOZTRA_DATA_DIR wins over everything
        let p = resolve_data_paths_with(
            Some(&os_data),
            Some(&exe_dir),
            Some(voztra_env.as_os_str()),
            Some(legacy_env.as_os_str()),
            Some(portable_env.as_os_str()),
        );
        assert_eq!(p.root, voztra_env);
        assert!(!p.portable);
        assert!(p.legacy_root.is_none());

        // 2. TRANSCREVEDOR_DATA_DIR wins over portable and default
        let p = resolve_data_paths_with(
            Some(&os_data),
            Some(&exe_dir),
            None,
            Some(legacy_env.as_os_str()),
            Some(portable_env.as_os_str()),
        );
        assert_eq!(p.root, legacy_env);
        assert!(!p.portable);

        // 3a. PORTABLE_EXECUTABLE_DIR wins over .portable marker and default
        let p = resolve_data_paths_with(
            Some(&os_data),
            Some(&exe_dir),
            None,
            Some(OsStr::new("")),
            Some(portable_env.as_os_str()),
        );
        assert_eq!(p.root, portable_env.join("data"));
        assert!(p.portable);

        // 3b. .portable marker enables portable mode
        let p = resolve_data_paths_with(Some(&os_data), Some(&exe_dir), None, None, None);
        assert_eq!(p.root, exe_dir.join("data"));
        assert!(p.portable);

        // 4. Default OS data dir discovers legacy transcrevedor dir
        let non_portable_exe = tmp.path().join("bin");
        fs::create_dir_all(&non_portable_exe).unwrap();
        let p =
            resolve_data_paths_with(Some(&os_data), Some(&non_portable_exe), None, None, None);
        assert_eq!(p.root, os_data.join(APP_DIR_NAME));
        assert!(!p.portable);
        assert_eq!(p.legacy_root, Some(os_data.join(LEGACY_APP_DIR_NAME)));
    }

    #[test]
    fn ensure_writable_probes_and_cleans_up() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("data");
        ensure_writable(&target).unwrap();
        assert!(target.is_dir());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn ensure_writable_fails_when_target_is_a_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("not-a-dir");
        fs::write(&file, "hello").unwrap();
        let err = ensure_writable(&file).unwrap_err();
        assert!(matches!(err, StorageError::NotWritable { .. }));
    }
}
