//! Remote HTTP and Live WebSocket transcription engines (OpenAI, Gemini, custom).
//!
//! Implements all six v1.5 remote protocols with zero paid retries, recursive JSON
//! merging, API key redaction, strict Live ordering, and mockable transports.

pub mod common;
pub mod http;
pub mod live;
pub mod models;
pub mod runner;

pub use common::{
    CONNECT_TIMEOUT, CancellationToken, HTTP_ERROR_BODY_PREVIEW_CHARS, MAX_ERROR_CHARS,
    REDACTED_KEY_PLACEHOLDER, REQUEST_TIMEOUT, RemoteError, auth_header, build_http_client,
    compose_instructions, effective_instruction_mode, encode_base64, encode_pcm_i16_le,
    encode_wav_16k_mono, is_gemini, make_approximate_segment, merge_json, merge_object,
    parse_usage_record, resample_pcm_16_to_24, sanitize_error, truncate_chars, validate_base_url,
    validate_live_url, validate_profile, wav_to_pcm_16k_mono, wrap_pcm_wav,
};
pub use http::{HttpTranscription, parse_interaction_text, transcribe_wav};
pub use live::{
    LIVE_FINAL_TIMEOUT, LIVE_SESSION_MAX_SECONDS, LIVE_SETUP_TIMEOUT, LiveEvent, LiveResult,
    LiveSessionConfig, OPENAI_COMMIT_INTERVAL_SECONDS, PCM_16K_BYTES_PER_SECOND, PCM_CHUNK_BYTES,
    build_setup_payload, resolve_live_url, transcribe_live,
};
pub use models::{MAX_MODEL_PAGES, list_models};
pub use runner::{
    AudioChunk, BENCHMARK_WAV, RunSummary, aggregate_usage, run_chunked_http, run_live,
    test_with_benchmark_wav, test_with_wav,
};
