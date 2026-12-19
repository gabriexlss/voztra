//! Single-instance lock scoped to a data directory.
//!
//! Uses OS advisory exclusive locking via `std::fs::File::try_lock`. The lock
//! file is intentionally kept on disk after release to avoid POSIX inode-unlink
//! race conditions; the OS releases the lock cleanly when the handle is dropped
//! or the process exits.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::{Result, StorageError};

pub const LOCK_FILE_NAME: &str = "voztra.lock";

/// Exclusive lock guard ensuring only one Voztra instance uses a data directory.
#[derive(Debug)]
pub struct InstanceLock {
    file: File,
    path: PathBuf,
}

impl InstanceLock {
    /// Attempts to acquire the exclusive lock inside `data_dir`.
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join(LOCK_FILE_NAME);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        match file.try_lock() {
            Ok(()) => {
                // Record holder PID strictly for human diagnostics.
                let _ = file.set_len(0);
                let _ = file.seek(SeekFrom::Start(0));
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self { file, path })
            }
            Err(TryLockError::WouldBlock) => Err(StorageError::InstanceLocked { path }),
            Err(TryLockError::Error(err)) => Err(StorageError::Io(err)),
        }
    }

    /// Returns the path of the underlying lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn acquires_blocks_second_and_releases_on_drop() {
        let dir = TempDir::new().unwrap();
        let first = InstanceLock::acquire(dir.path()).unwrap();
        assert_eq!(first.path(), dir.path().join(LOCK_FILE_NAME));

        let second = InstanceLock::acquire(dir.path());
        assert!(matches!(second, Err(StorageError::InstanceLocked { .. })));

        drop(first);

        let third = InstanceLock::acquire(dir.path()).unwrap();
        assert_eq!(third.path(), dir.path().join(LOCK_FILE_NAME));
    }

    #[test]
    fn different_directories_do_not_conflict() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let _lock_a = InstanceLock::acquire(dir_a.path()).unwrap();
        let _lock_b = InstanceLock::acquire(dir_b.path()).unwrap();
    }
}
