//! Atomic file writes with Windows sharing-violation retries.
//!
//! Writes UTF-8 (or raw bytes) to `<path>.<uuid>.tmp` in the same directory,
//! calls `sync_all`, and renames over the target without ever deleting the
//! target file first.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use uuid::Uuid;

use crate::error::Result;

const MAX_RENAME_RETRIES: u32 = 10;
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Atomically writes a UTF-8 string to `path`.
pub fn write_atomic(path: impl AsRef<Path>, content: &str) -> Result<()> {
    write_atomic_bytes(path, content.as_bytes())
}

/// Atomically writes raw bytes to `path`.
pub fn write_atomic_bytes(path: impl AsRef<Path>, content: &[u8]) -> Result<()> {
    let target = path.as_ref();
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = temp_path_for(target);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;

    let write_res = (|| -> std::io::Result<()> {
        file.write_all(content)?;
        file.sync_all()?;
        Ok(())
    })();

    // Explicitly close before renaming (required on Windows and good hygiene everywhere).
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    let rename_res = rename_with_retries(&tmp_path, target, MAX_RENAME_RETRIES, RETRY_DELAY);
    if let Err(err) = rename_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    Ok(())
}

/// Atomically serializes `value` as compact JSON and writes it to `path`.
pub fn write_json_atomic<T: Serialize + ?Sized>(path: impl AsRef<Path>, value: &T) -> Result<()> {
    let json = serde_json::to_string(value)?;
    write_atomic(path, &json)
}

/// Atomically serializes `value` as 2-space pretty JSON and writes it to `path`.
pub fn write_json_pretty_atomic<T: Serialize + ?Sized>(
    path: impl AsRef<Path>,
    value: &T,
) -> Result<()> {
    let json = serde_json::to_string_pretty(value)?;
    write_atomic(path, &json)
}

fn temp_path_for(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_name = format!("{file_name}.{}.tmp", Uuid::new_v4());
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

fn is_retryable_rename_error(err: &std::io::Error) -> bool {
    if !cfg!(windows) {
        return false;
    }
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    // Windows ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn rename_with_retries(
    from: &Path,
    to: &Path,
    max_retries: u32,
    delay: Duration,
) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if attempt < max_retries && is_retryable_rename_error(&err) => {
                attempt += 1;
                thread::sleep(delay);
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn writes_and_replaces_atomically_without_leaving_tmp() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("state.json");

        write_atomic(&target, "{\"v\":1}").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":1}");

        write_atomic(&target, "{\"v\":2}").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":2}");

        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["state.json"]);
    }

    #[test]
    fn creates_missing_parent_directories() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("nested").join("dir").join("out.txt");
        write_atomic(&target, "olá mundo").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "olá mundo");
    }

    #[test]
    fn preserves_target_and_cleans_tmp_on_rename_error() {
        let dir = TempDir::new().unwrap();
        // Attempting to rename a file over an existing non-empty directory fails.
        let target_dir = dir.path().join("existing_dir");
        fs::create_dir(&target_dir).unwrap();
        fs::write(target_dir.join("keep.txt"), "safe").unwrap();

        let err = write_atomic(&target_dir, "overwrite");
        assert!(err.is_err());
        assert_eq!(
            fs::read_to_string(target_dir.join("keep.txt")).unwrap(),
            "safe"
        );

        let left_over_tmps: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            left_over_tmps.is_empty(),
            "leftover tmp: {left_over_tmps:?}"
        );
    }

    #[test]
    fn write_json_helpers_round_trip() {
        let dir = TempDir::new().unwrap();
        let compact = dir.path().join("compact.json");
        let pretty = dir.path().join("pretty.json");
        let payload = serde_json::json!({ "a": 1, "b": "dois" });

        write_json_atomic(&compact, &payload).unwrap();
        write_json_pretty_atomic(&pretty, &payload).unwrap();

        assert_eq!(
            fs::read_to_string(&compact).unwrap(),
            r#"{"a":1,"b":"dois"}"#
        );
        assert!(
            fs::read_to_string(&pretty)
                .unwrap()
                .contains("\n  \"a\": 1")
        );
    }
}
