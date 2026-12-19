//! Local whisper.cpp inference engine, GGML catalog, resumable downloader,
//! Voice Activity Detection, device discovery, and benchmark runner.

pub mod benchmark;
pub mod catalog;
pub mod devices;
pub mod download;
pub mod engine;
pub mod error;
pub mod progress;
pub mod vad;

pub use benchmark::{
    BUNDLED_BENCHMARK_WAV, current_process_rss_bytes, decode_wav_to_16k_mono, run_benchmark,
    run_benchmark_file, run_benchmark_samples,
};
pub use catalog::{
    CUSTOM_MODELS_DIR, DEFAULT_HF_BASE_URL, ModelArtifact, available_quantizations, catalog,
    default_quantization, delete_model, exact_artifact, has_ggml_magic, local_model_path,
    occupied_bytes, resolve_artifact, validate_custom_model_name, validate_safe_file_path,
    validate_safe_subdir,
};
pub use devices::{DeviceTarget, list_devices, logical_cpu_count, supported_compute_types};
pub use download::{
    DownloadOptions, DownloadProgress, build_client, compute_sha256, download_artifact,
    download_url_to_path, fetch_remote_size, fetch_remote_size_url,
};
pub use engine::{
    AudioBlock, DEFAULT_BEAM_SIZE, InferenceEvent, MAX_CONTEXT_PROMPT_CHARS, TranscribeConfig,
    TranscriptionSummary, WhisperEngine, tail_chars,
};
pub use error::{Result, WhisperEngineError};
pub use progress::{ProgressTracker, ProgressUpdate};
pub use vad::{SAMPLE_RATE, SpeechSpan, VadConfig, detect_speech_spans, restore_timestamp};
