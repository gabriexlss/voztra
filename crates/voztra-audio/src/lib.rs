//! Audio and video audio-track decoding (MP4, MKV, MOV, WEBM via `symphonia`, with optional
//! runtime `ffmpeg` fallback for codecs/containers outside pure-Rust `symphonia` such as Opus),
//! resampling to 16 kHz mono PCM, WAV encoding, and microphone capture.

pub mod decode;
mod ffmpeg;
pub mod mic;
pub mod resample;
pub mod wav;

use std::path::PathBuf;

use thiserror::Error;

pub use decode::{
    AudioBlock, AudioBlockIterator, DecodeConfig, decode_blocks, decode_to_16khz_mono,
};
pub use mic::{
    AudioInputDevice, CapturePipeline, CaptureSender, FrameReceiver, MicCaptureConfig, MicFrame,
    MicrophoneCapture, StartedPipeline, list_input_devices,
};
pub use resample::{MonoResampler, downmix_interleaved_to_mono, downmix_planar_to_mono};
pub use wav::{
    encode_wav_16khz_mono, encode_wav_interleaved, encode_wav_mono, f32_to_pcm16_le,
    f32_to_pcm16_samples, pcm16_le_to_f32, pcm16_to_f32_samples,
};

/// Audio file extensions presented in native file pickers.
///
/// Note: actual stream validity is always determined by probing container contents.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "m4b", "m4p", "m4r", "ogg", "opus", "flac", "aac", "aiff", "aif", "caf",
    "wma",
];

/// Video file extensions whose audio track can be extracted for transcription.
///
/// MP4, MOV, M4V, MKV, and WebM are demuxed natively via `symphonia`; codecs not decoded
/// natively (e.g., Opus in WebM/MKV/MP4, AC-3, E-AC-3, DTS) and containers like AVI use an
/// optional runtime `ffmpeg` fallback when installed on `PATH`.
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "webm", "m4v", "avi"];

/// Combined audio and video extensions presented in the default native file picker filter.
pub const MEDIA_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "m4b", "m4p", "m4r", "ogg", "opus", "flac", "aac", "aiff", "aif", "caf",
    "wma", "mp4", "mkv", "mov", "webm", "m4v", "avi",
];

/// Canonical sample rate expected by Whisper and remote transcription APIs.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Default chunk duration in seconds for file/REST/Whisper transcription.
pub const DEFAULT_BLOCK_SECONDS: f64 = 30.0;
/// Default chunk duration in seconds for live streaming transcription.
pub const DEFAULT_LIVE_BLOCK_SECONDS: f64 = 1.0;
/// Default bounded frame queue capacity matching v1.5 backpressure limits.
pub const DEFAULT_MIC_QUEUE_CAPACITY: usize = 64;

/// Errors emitted by `voztra-audio`.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("I/O error{}: {source}", path.as_ref().map(|p| format!(" ({})", p.display())).unwrap_or_default())]
    Io {
        path: Option<PathBuf>,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid audio configuration: {0}")]
    InvalidConfig(String),

    #[error("failed to open or probe audio container: {0}")]
    Probe(String),

    #[error("file contains no audio stream")]
    NoAudioStream,

    #[error("unsupported audio codec: {0}")]
    UnsupportedCodec(String),

    #[error("failed to decode audio stream: {0}")]
    Decode(String),

    #[error("audio resampling error: {0}")]
    Resample(String),

    #[error("audio stream decoded zero samples")]
    EmptyAudio,

    #[error("no audio input device available")]
    NoInputDevice,

    #[error("audio input device not found: {0}")]
    DeviceNotFound(String),

    #[error("microphone capture error: {0}")]
    Capture(String),

    #[error("audio capture queue overflow: consumer is too slow")]
    QueueOverflow,
}
