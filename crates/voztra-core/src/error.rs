//! Structured errors returned by `voztra-core`.

use thiserror::Error;

/// Unified error type for orchestration, worker supervision, and updates.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    Storage(#[from] voztra_storage::StorageError),

    #[error(transparent)]
    Audio(#[from] voztra_audio::AudioError),

    #[error(transparent)]
    Remote(#[from] voztra_remote::RemoteError),

    #[error(transparent)]
    Telemetry(#[from] voztra_telemetry::TelemetryError),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Engine is busy: {0}")]
    Busy(String),

    #[error("Worker failed to start: {0}")]
    WorkerSpawn(String),

    #[error("Worker timed out: {0}")]
    WorkerTimeout(String),

    #[error("Worker crashed or exited unexpectedly: {0}")]
    WorkerCrashed(String),

    #[error("Worker rejected command: {0}")]
    WorkerRejected(String),

    #[error("Worker generation is stale")]
    WorkerStale,

    #[error("Model is not loaded")]
    ModelNotLoaded,

    #[error("Model is already loaded")]
    ModelAlreadyLoaded,

    #[error("Operation cancelled")]
    Cancelled,

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Confirmation declined or expired")]
    ConfirmationDenied,

    #[error("Update error: {0}")]
    Update(String),

    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
}

pub type Result<T> = std::result::Result<T, CoreError>;
