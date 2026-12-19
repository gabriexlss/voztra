//! Shared configuration, JSON merging, instruction composition, sanitization,
//! audio encoding, and cancellation primitives for remote transcription engines.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value};
use thiserror::Error;
use tokio::sync::Notify;
use url::Url;
use voztra_protocol::{
    ApiProtocol, ApiUsageRecord, EngineProfile, InstructionMode, Segment, SegmentTiming,
};

/// TCP/TLS connect timeout matching v1.5 (`httpx.Timeout(120, connect=15)`).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Per-request timeout matching v1.5 (`httpx.Timeout(120, connect=15)`).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Maximum characters included from a non-2xx HTTP response body preview.
pub const HTTP_ERROR_BODY_PREVIEW_CHARS: usize = 1600;

/// Maximum characters in any sanitized error message returned to callers/UI.
pub const MAX_ERROR_CHARS: usize = 2000;

/// Placeholder replacing any occurrence of the API key inside error strings.
pub const REDACTED_KEY_PLACEHOLDER: &str = "[chave removida]";

/// Standard remote PCM sample rate (16 kHz mono s16le).
pub const PCM_SAMPLE_RATE_16K: u32 = 16_000;

/// OpenAI Realtime PCM sample rate (24 kHz mono s16le).
pub const PCM_SAMPLE_RATE_24K: u32 = 24_000;

/// Errors returned by remote HTTP and Live WebSocket engines.
///
/// Every error message constructed by this crate is sanitized to redact the
/// profile API key and truncated to [`MAX_ERROR_CHARS`].
#[derive(Debug, Error)]
pub enum RemoteError {
    #[error("{0}")]
    Validation(String),

    #[error("HTTP {status}: {body}")]
    Http { status: u16, body: String },

    #[error("{0}")]
    EmptyResponse(String),

    #[error("Interação não concluída pelo provedor (status: {status}).")]
    IncompleteInteraction { status: String },

    #[error("{0}")]
    WebSocket(String),

    #[error("{0}")]
    Protocol(String),

    #[error("{0}")]
    Timeout(String),

    #[error("Listagem excedeu {0} páginas; informe o identificador manualmente.")]
    TooManyPages(usize),

    #[error("{0}")]
    Cancelled(String),
}

impl RemoteError {
    /// Returns a copy of this error with any occurrence of `api_key` redacted
    /// and message length capped at [`MAX_ERROR_CHARS`].
    pub fn sanitized(self, api_key: &str) -> Self {
        match self {
            Self::Validation(msg) => Self::Validation(sanitize_error(&msg, api_key)),
            Self::Http { status, body } => {
                let redacted = sanitize_error(&body, api_key);
                Self::Http {
                    status,
                    body: truncate_chars(&redacted, HTTP_ERROR_BODY_PREVIEW_CHARS),
                }
            }
            Self::EmptyResponse(msg) => Self::EmptyResponse(sanitize_error(&msg, api_key)),
            Self::IncompleteInteraction { status } => Self::IncompleteInteraction {
                status: sanitize_error(&status, api_key),
            },
            Self::WebSocket(msg) => Self::WebSocket(sanitize_error(&msg, api_key)),
            Self::Protocol(msg) => Self::Protocol(sanitize_error(&msg, api_key)),
            Self::Timeout(msg) => Self::Timeout(sanitize_error(&msg, api_key)),
            Self::TooManyPages(pages) => Self::TooManyPages(pages),
            Self::Cancelled(msg) => Self::Cancelled(sanitize_error(&msg, api_key)),
        }
    }
}

/// Lightweight, dependency-free async cancellation token shared across HTTP and Live tasks.
#[derive(Clone, Default)]
pub struct CancellationToken {
    inner: Arc<CancelState>,
}

#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    notify: Notify,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        if !self.inner.cancelled.swap(true, Ordering::SeqCst) {
            self.inner.notify.notify_waiters();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves once [`cancel`](Self::cancel) has been called (immediately if already cancelled).
    pub async fn cancelled(&self) {
        loop {
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
            if self.is_cancelled() {
                return;
            }
        }
    }
}

/// Returns `true` for Gemini REST and Live protocols.
pub const fn is_gemini(protocol: ApiProtocol) -> bool {
    matches!(
        protocol,
        ApiProtocol::GeminiContent | ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive
    )
}

/// Returns the effective [`InstructionMode`] for a profile, matching v1.5 defaults.
///
/// Defaults to [`InstructionMode::None`] for `gemini-interactions` and `gemini-live`,
/// and [`InstructionMode::User`] for all other protocols.
pub fn effective_instruction_mode(profile: &EngineProfile) -> InstructionMode {
    profile.instruction_mode.unwrap_or(match profile.protocol {
        ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive => InstructionMode::None,
        ApiProtocol::OpenaiTranscription
        | ApiProtocol::OpenaiChat
        | ApiProtocol::GeminiContent
        | ApiProtocol::OpenaiLive => InstructionMode::User,
    })
}

/// Composes the effective prompt sent to a provider.
///
/// Returns `""` when the effective instruction mode is [`InstructionMode::None`].
/// Otherwise joins non-empty trimmed `base_prompt` and `instructions` with `"\n\n"`.
pub fn compose_instructions(profile: &EngineProfile) -> String {
    if effective_instruction_mode(profile) == InstructionMode::None {
        return String::new();
    }
    let parts: Vec<&str> = [profile.base_prompt.trim(), profile.instructions.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("\n\n")
}

/// Recursively deep-merges `extra` into `base` without mutating either input.
///
/// `extra` (`profile.advanced`) always wins on conflicting keys, scalars, arrays, and nulls.
/// When both `base[k]` and `extra[k]` are JSON objects, they are merged recursively.
pub fn merge_json(base: &Value, extra: &Map<String, Value>) -> Value {
    match base {
        Value::Object(base_map) => Value::Object(merge_object(base_map, extra)),
        other => other.clone(),
    }
}

/// Recursively deep-merges two JSON object maps without mutating either input.
pub fn merge_object(base: &Map<String, Value>, extra: &Map<String, Value>) -> Map<String, Value> {
    let mut result = base.clone();
    for (key, extra_val) in extra {
        match (result.get(key), extra_val) {
            (Some(Value::Object(base_child)), Value::Object(extra_child)) => {
                result.insert(
                    key.clone(),
                    Value::Object(merge_object(base_child, extra_child)),
                );
            }
            _ => {
                result.insert(key.clone(), extra_val.clone());
            }
        }
    }
    result
}

/// Truncates `text` to at most `max_chars` Unicode scalar values.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    truncated
}

/// Sanitizes an error message by replacing every occurrence of `api_key` with
/// `[chave removida]` and truncating to [`MAX_ERROR_CHARS`] characters.
pub fn sanitize_error(message: &str, api_key: &str) -> String {
    let redacted = if api_key.is_empty() {
        message.to_string()
    } else {
        message.replace(api_key, REDACTED_KEY_PLACEHOLDER)
    };
    truncate_chars(&redacted, MAX_ERROR_CHARS)
}

/// Validates only the HTTP/HTTPS `base_url` (used for model listing where `model` may be empty).
pub fn validate_base_url(base_url: &str) -> Result<Url, RemoteError> {
    let parsed = Url::parse(base_url.trim())
        .map_err(|_| RemoteError::Validation("URL base inválida.".to_string()))?;
    let valid_scheme = matches!(parsed.scheme(), "http" | "https");
    let has_host = parsed.host_str().is_some_and(|h| !h.is_empty());
    let no_credentials = parsed.username().is_empty() && parsed.password().is_none();
    if !valid_scheme || !has_host || !no_credentials {
        return Err(RemoteError::Validation("URL base inválida.".to_string()));
    }
    Ok(parsed)
}

/// Validates an optional WebSocket `live_url`.
pub fn validate_live_url(live_url: &str) -> Result<Url, RemoteError> {
    let parsed = Url::parse(live_url.trim())
        .map_err(|_| RemoteError::Validation("URL Live inválida.".to_string()))?;
    let valid_scheme = matches!(parsed.scheme(), "ws" | "wss");
    let has_host = parsed.host_str().is_some_and(|h| !h.is_empty());
    let no_credentials = parsed.username().is_empty() && parsed.password().is_none();
    let no_fragment = parsed.fragment().is_none();
    if !valid_scheme || !has_host || !no_credentials || !no_fragment {
        return Err(RemoteError::Validation("URL Live inválida.".to_string()));
    }
    for (k, _) in parsed.query_pairs() {
        let lower = k.to_ascii_lowercase();
        if lower.contains("key")
            || lower.contains("token")
            || lower.contains("secret")
            || lower.contains("authorization")
        {
            return Err(RemoteError::Validation(
                "A URL Live não pode conter chaves ou tokens na query string.".to_string(),
            ));
        }
    }
    Ok(parsed)
}

/// Validates an [`EngineProfile`] before executing a transcription request.
pub fn validate_profile(profile: &EngineProfile) -> Result<(), RemoteError> {
    if profile.model.trim().is_empty() {
        return Err(RemoteError::Validation(
            "Selecione ou informe um modelo. O teste é opcional.".to_string(),
        ));
    }
    validate_base_url(&profile.base_url)?;
    if profile.protocol.is_live() && !profile.live_url.trim().is_empty() {
        validate_live_url(&profile.live_url)?;
    }
    Ok(())
}

/// Returns the authentication header `(name, value)` for a protocol and key.
///
/// Returns `None` when `api_key` is empty so local servers (e.g. `localhost`)
/// work without an unnecessary authorization header.
pub fn auth_header(protocol: ApiProtocol, api_key: &str) -> Option<(&'static str, String)> {
    if api_key.is_empty() {
        return None;
    }
    if is_gemini(protocol) {
        Some(("x-goog-api-key", api_key.to_string()))
    } else {
        Some(("authorization", format!("Bearer {api_key}")))
    }
}

/// Builds a configured [`reqwest::Client`] with v1.5 timeouts, no redirects, and no retries.
pub fn build_http_client(
    protocol: ApiProtocol,
    api_key: &str,
) -> Result<reqwest::Client, RemoteError> {
    let mut headers = HeaderMap::new();
    if let Some((name, value)) = auth_header(protocol, api_key) {
        let header_name = HeaderName::from_static(name);
        let mut header_value = HeaderValue::from_str(&value).map_err(|e| {
            RemoteError::Validation(sanitize_error(
                &format!("Cabeçalho de autenticação inválido: {e}"),
                api_key,
            ))
        })?;
        header_value.set_sensitive(true);
        headers.insert(header_name, header_value);
    }

    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(headers)
        .build()
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))
}

/// Parses a JSON response body or converts non-2xx statuses to a sanitized [`RemoteError::Http`].
///
/// Never includes request metadata or headers in the error message.
pub async fn parse_response_json(
    response: reqwest::Response,
    api_key: &str,
) -> Result<Value, RemoteError> {
    let status = response.status();
    if !status.is_success() {
        let raw_body = response.text().await.unwrap_or_default();
        let preview = truncate_chars(
            &sanitize_error(&raw_body, api_key),
            HTTP_ERROR_BODY_PREVIEW_CHARS,
        );
        return Err(RemoteError::Http {
            status: status.as_u16(),
            body: preview,
        });
    }
    let body = response
        .text()
        .await
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
    serde_json::from_str(&body).map_err(|e| {
        RemoteError::Protocol(sanitize_error(
            &format!("Resposta JSON inválida: {e}"),
            api_key,
        ))
    })
}

/// Base64-encodes raw bytes using the standard alphabet.
pub fn encode_base64(bytes: &[u8]) -> String {
    BASE64_STANDARD.encode(bytes)
}

/// Decodes a standard base64 string into bytes.
pub fn decode_base64(encoded: &str) -> Result<Vec<u8>, RemoteError> {
    BASE64_STANDARD
        .decode(encoded.trim())
        .map_err(|e| RemoteError::Validation(format!("Áudio base64 inválido: {e}")))
}

/// Encodes normalized `f32` audio samples (`[-1.0, 1.0]`) as little-endian 16-bit PCM bytes.
pub fn encode_pcm_i16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let value = (clamped * 32_767.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Wraps normalized `f32` 16 kHz mono samples in a standard RIFF/WAVE PCM16 container.
pub fn encode_wav_16k_mono(samples: &[f32]) -> Vec<u8> {
    let pcm = encode_pcm_i16_le(samples);
    wrap_pcm_wav(&pcm, PCM_SAMPLE_RATE_16K, 1)
}

/// Wraps raw little-endian 16-bit PCM bytes in a RIFF/WAVE header.
pub fn wrap_pcm_wav(pcm_bytes: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let bits_per_sample: u16 = 16;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * u32::from(block_align);
    let data_len = pcm_bytes.len() as u32;
    let riff_len = 36u32.saturating_add(data_len);

    let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm_bytes);
    wav
}

/// Linearly resamples mono 16-bit little-endian PCM from `src_rate` to `dst_rate`.
pub fn resample_pcm_i16_le(pcm_bytes: &[u8], src_rate: u32, dst_rate: u32) -> Vec<u8> {
    if src_rate == dst_rate || pcm_bytes.len() < 2 || src_rate == 0 || dst_rate == 0 {
        return pcm_bytes.to_vec();
    }
    let sample_count = pcm_bytes.len() / 2;
    let samples: Vec<f32> = pcm_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b) as f32)
        .collect();
    let out_len = ((sample_count as u64 * u64::from(dst_rate)) / u64::from(src_rate)) as usize;
    let mut out = Vec::with_capacity(out_len * 2);
    let ratio = src_rate as f64 / dst_rate as f64;
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = samples[idx.min(sample_count - 1)];
        let s1 = samples[(idx + 1).min(sample_count - 1)];
        let val = (s0 + (s1 - s0) * frac).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        out.extend_from_slice(&val.to_le_bytes());
    }
    out
}

/// Resamples 16 kHz mono s16le PCM to 24 kHz mono s16le PCM (required by OpenAI Live).
pub fn resample_pcm_16_to_24(pcm_16k_le: &[u8]) -> Vec<u8> {
    resample_pcm_i16_le(pcm_16k_le, PCM_SAMPLE_RATE_16K, PCM_SAMPLE_RATE_24K)
}

/// Extracts mono 16 kHz s16le PCM bytes from a RIFF/WAVE PCM16 buffer.
///
/// Supports arbitrary channel counts (averaged to mono) and sample rates
/// (linearly resampled to 16 kHz, e.g. 22050 Hz `assets/benchmark.wav`).
pub fn wav_to_pcm_16k_mono(wav_bytes: &[u8]) -> Result<Vec<u8>, RemoteError> {
    if wav_bytes.len() < 12 || &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        return Err(RemoteError::Validation(
            "Arquivo WAV inválido para teste Live.".to_string(),
        ));
    }

    let mut pos = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= wav_bytes.len() {
        let id = &wav_bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            wav_bytes[pos + 4],
            wav_bytes[pos + 5],
            wav_bytes[pos + 6],
            wav_bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if pos + size > wav_bytes.len() {
            return Err(RemoteError::Validation("Bloco WAV truncado.".to_string()));
        }
        let chunk = &wav_bytes[pos..pos + size];
        match id {
            b"fmt " if chunk.len() >= 16 => {
                audio_format = Some(u16::from_le_bytes([chunk[0], chunk[1]]));
                channels = Some(u16::from_le_bytes([chunk[2], chunk[3]]));
                sample_rate = Some(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
                bits_per_sample = Some(u16::from_le_bytes([chunk[14], chunk[15]]));
            }
            b"data" => {
                data_slice = Some(chunk);
            }
            _ => {}
        }
        pos += size + (size % 2);
    }

    let (fmt, ch, sr, bps, raw) = match (
        audio_format,
        channels,
        sample_rate,
        bits_per_sample,
        data_slice,
    ) {
        (Some(f), Some(c), Some(s), Some(b), Some(d)) => (f, c, s, b, d),
        _ => {
            return Err(RemoteError::Validation(
                "Cabeçalho WAV incompleto para teste Live.".to_string(),
            ));
        }
    };
    if fmt != 1 || bps != 16 || ch == 0 || sr == 0 {
        return Err(RemoteError::Validation(
            "Apenas WAV PCM 16-bit é suportado para teste Live.".to_string(),
        ));
    }

    let mono_bytes = if ch == 1 {
        raw[..raw.len() - (raw.len() % 2)].to_vec()
    } else {
        let frame_size = usize::from(ch) * 2;
        let frames = raw.len() / frame_size;
        let mut mono = Vec::with_capacity(frames * 2);
        for frame in raw[..frames * frame_size].chunks_exact(frame_size) {
            let sum: i32 = frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i32::from(i16::from_le_bytes(*b)))
                .sum();
            let avg = (sum / i32::from(ch)).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            mono.extend_from_slice(&avg.to_le_bytes());
        }
        mono
    };

    Ok(resample_pcm_i16_le(&mono_bytes, sr, PCM_SAMPLE_RATE_16K))
}

/// Creates a segment marked with [`SegmentTiming::Approximate`].
pub fn make_approximate_segment(start: f64, end: f64, text: String) -> Segment {
    Segment {
        timing: Some(SegmentTiming::Approximate),
        start,
        end,
        text,
        words: Vec::new(),
    }
}

/// Extracts a normalized [`ApiUsageRecord`] from OpenAI or Gemini usage JSON payloads.
pub fn parse_usage_record(
    raw: &Value,
    model: &str,
    protocol: ApiProtocol,
) -> Option<ApiUsageRecord> {
    if raw.is_null() {
        return None;
    }
    let obj = raw.as_object()?;
    let input_tokens = obj
        .get("input_tokens")
        .or_else(|| obj.get("prompt_tokens"))
        .or_else(|| obj.get("promptTokenCount"))
        .or_else(|| obj.get("total_input_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = obj
        .get("output_tokens")
        .or_else(|| obj.get("completion_tokens"))
        .or_else(|| obj.get("candidatesTokenCount"))
        .or_else(|| obj.get("total_output_tokens"))
        .and_then(Value::as_u64);
    let total_tokens = obj
        .get("total_tokens")
        .or_else(|| obj.get("totalTokenCount"))
        .and_then(Value::as_u64);
    let audio_seconds = obj
        .get("seconds")
        .or_else(|| obj.get("audio_seconds"))
        .and_then(Value::as_f64);

    let provider = if is_gemini(protocol) {
        "gemini"
    } else {
        "openai"
    };

    Some(ApiUsageRecord {
        input_tokens,
        output_tokens,
        total_tokens,
        audio_seconds,
        estimated_cost_usd: None,
        model: if model.is_empty() {
            None
        } else {
            Some(model.to_string())
        },
        provider: Some(provider.to_string()),
        raw: Some(raw.clone()),
    })
}
