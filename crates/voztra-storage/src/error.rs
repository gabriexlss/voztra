//! Error types for `voztra-storage`.

use std::path::PathBuf;

use thiserror::Error;

/// Unified error type returned by storage, locking, keyring, and export operations.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Corrupt data in {path}: {message}")]
    CorruptData { path: PathBuf, message: String },

    #[error("Another Voztra instance holds the data directory lock at {path}")]
    InstanceLocked { path: PathBuf },

    #[error("Secure OS keyring unavailable: {0}")]
    InsecureStorage(String),

    #[error("Keyring backend error: {0}")]
    SecretBackend(String),

    #[error("Data directory is not writable ({path}): {source}")]
    NotWritable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("Invalid export format: {0}")]
    InvalidExportFormat(String),
}

impl From<voztra_protocol::ParseExportFormatError> for StorageError {
    fn from(err: voztra_protocol::ParseExportFormatError) -> Self {
        Self::InvalidExportFormat(err.0)
    }
}

pub type Result<T> = std::result::Result<T, StorageError>;
