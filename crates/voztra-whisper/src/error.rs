//! Error types for local Whisper catalog, download, device, and inference operations.

use std::path::PathBuf;

use thiserror::Error;
use voztra_protocol::{ModelId, ModelQuantization};

/// Result alias for `voztra-whisper` operations.
pub type Result<T> = std::result::Result<T, WhisperEngineError>;

/// Structured errors returned by `voztra-whisper`.
#[derive(Debug, Error)]
pub enum WhisperEngineError {
    #[error("Unknown model: {0}")]
    UnknownModel(String),

    #[error("Invalid model identifier: {0}")]
    InvalidModelId(String),

    #[error("Unsafe path rejected ({path}): {reason}")]
    UnsafePath { path: PathBuf, reason: String },

    #[error("Quantization {quantization} is not available for model '{model}'")]
    UnsupportedQuantization {
        model: ModelId,
        quantization: ModelQuantization,
    },

    #[error("Unload the current model before loading another one")]
    ModelAlreadyLoaded,

    #[error("Load a model manually before running inference")]
    ModelNotLoaded,

    #[error("Model '{model}' ({quantization}) is not installed locally")]
    ModelNotInstalled {
        model: ModelId,
        quantization: ModelQuantization,
    },

    #[error("Transcription options diverge from the loaded model: {0}")]
    OptionsMismatch(String),

    #[error("Invalid compute device: {0}")]
    InvalidDevice(String),

    #[error("Invalid thread count {threads}; expected 1..={max}")]
    InvalidThreads { threads: u32, max: u32 },

    #[error("Audio contains no decodable samples")]
    NoAudioSamples,

    #[error("Operation cancelled")]
    Cancelled,

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Unexpected HTTP status {status} for {url}")]
    HttpStatus { status: u16, url: String },

    #[error("Invalid download response: {0}")]
    InvalidDownload(String),

    #[error("SHA-256 checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Whisper inference failed: {0}")]
    Inference(String),

    #[error("Audio decode failed: {0}")]
    AudioDecode(String),

    #[error("Background task failed: {0}")]
    TaskJoin(String),
}
