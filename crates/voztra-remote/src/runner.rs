//! High-level remote runner for chunked REST jobs, Live streams, and synthetic tests.

use std::time::Instant;

use futures_util::{Stream, stream};
use voztra_protocol::{
    ApiProtocol, ApiUsageRecord, EngineProfile, EngineTest, Segment, WorkerEvent,
};

use crate::common::{
    CancellationToken, RemoteError, is_gemini, make_approximate_segment, validate_profile,
    wav_to_pcm_16k_mono,
};
use crate::http::transcribe_wav;
use crate::live::{LiveEvent, LiveSessionConfig, transcribe_live};

/// Bundled synthetic audio clip carried over from v1.5 for explicit connection tests.
pub const BENCHMARK_WAV: &[u8] = include_bytes!("../../../assets/benchmark.wav");

/// One WAV audio chunk passed to [`run_chunked_http`].
#[derive(Debug, Clone)]
pub struct AudioChunk {
    /// Start offset in seconds within the full audio file.
    pub offset: f64,
    /// Encoded WAV bytes (16 kHz mono PCM16).
    pub wav_bytes: Vec<u8>,
    /// Duration of this chunk in seconds.
    pub chunk_duration: f64,
    /// Total duration of the source audio file, if known.
    pub total_duration: Option<f64>,
}

/// Aggregated result of a chunked REST or Live transcription run.
#[derive(Debug, Clone)]
pub struct RunSummary {
    pub cancelled: bool,
    pub segments: Vec<Segment>,
    pub text: String,
    pub usage: Option<ApiUsageRecord>,
    pub usages: Vec<ApiUsageRecord>,
    pub elapsed: f64,
    pub duration: Option<f64>,
    pub model: String,
}

/// Sums numeric usage counters across multiple chunks or Live sessions.
pub fn aggregate_usage(
    usages: &[ApiUsageRecord],
    model: &str,
    protocol: ApiProtocol,
) -> Option<ApiUsageRecord> {
    if usages.is_empty() {
        return None;
    }
    let mut input_tokens: Option<u64> = None;
    let mut output_tokens: Option<u64> = None;
    let mut total_tokens: Option<u64> = None;
    let mut audio_seconds: Option<f64> = None;
    let mut estimated_cost_usd: Option<f64> = None;

    for record in usages {
        if let Some(v) = record.input_tokens {
            input_tokens = Some(input_tokens.unwrap_or(0).saturating_add(v));
        }
        if let Some(v) = record.output_tokens {
            output_tokens = Some(output_tokens.unwrap_or(0).saturating_add(v));
        }
        if let Some(v) = record.total_tokens {
            total_tokens = Some(total_tokens.unwrap_or(0).saturating_add(v));
        }
        if let Some(v) = record.audio_seconds {
            audio_seconds = Some(audio_seconds.unwrap_or(0.0) + v);
        }
        if let Some(v) = record.estimated_cost_usd {
            estimated_cost_usd = Some(estimated_cost_usd.unwrap_or(0.0) + v);
        }
    }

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
        estimated_cost_usd,
        model: if model.is_empty() {
            None
        } else {
            Some(model.to_string())
        },
        provider: Some(provider.to_string()),
        raw: if usages.len() == 1 {
            usages[0].raw.clone()
        } else {
            Some(serde_json::Value::Array(
                usages.iter().filter_map(|u| u.raw.clone()).collect(),
            ))
        },
    })
}

/// Orchestrates chunked HTTP REST transcription over an iterator of [`AudioChunk`]s.
///
/// Marks all emitted segments `timing: approximate`, respects `cancel` between and during
/// chunk requests, rejects empty output when not cancelled, and emits [`WorkerEvent`]s.
pub async fn run_chunked_http<I, F>(
    profile: &EngineProfile,
    api_key: &str,
    job_id: &str,
    chunks: I,
    cancel: CancellationToken,
    mut on_event: F,
) -> Result<RunSummary, RemoteError>
where
    I: IntoIterator<Item = AudioChunk>,
    F: FnMut(WorkerEvent),
{
    let result =
        run_chunked_http_inner(profile, api_key, job_id, chunks, &cancel, &mut on_event).await;
    result.map_err(|err| err.sanitized(api_key))
}

async fn run_chunked_http_inner<I, F>(
    profile: &EngineProfile,
    api_key: &str,
    job_id: &str,
    chunks: I,
    cancel: &CancellationToken,
    on_event: &mut F,
) -> Result<RunSummary, RemoteError>
where
    I: IntoIterator<Item = AudioChunk>,
    F: FnMut(WorkerEvent),
{
    validate_profile(profile)?;
    if profile.protocol.is_live() {
        return Err(RemoteError::Validation(
            "Use run_live para protocolos WebSocket Live.".to_string(),
        ));
    }

    let started = Instant::now();
    let mut segments = Vec::new();
    let mut texts = Vec::new();
    let mut usages = Vec::new();
    let mut known_duration: Option<f64> = None;

    for chunk in chunks {
        if cancel.is_cancelled() {
            break;
        }
        known_duration = chunk.total_duration.or(known_duration);
        let duration = chunk.total_duration;

        on_event(WorkerEvent::Stage {
            request_id: None,
            generation: None,
            job_id: Some(job_id.to_string()),
            message: "Enviando áudio e aguardando o provedor…".to_string(),
        });
        on_event(WorkerEvent::Progress {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
            percent: duration
                .filter(|&d| d > 0.0)
                .map(|d| (chunk.offset / d * 100.0).min(99.9)),
            processed: Some(chunk.offset),
            duration,
            elapsed: Some(started.elapsed().as_secs_f64()),
            speed: None,
            eta: None,
        });

        let transcription = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            res = transcribe_wav(profile, api_key, &chunk.wav_bytes) => res?,
        };
        if cancel.is_cancelled() {
            break;
        }

        let trimmed = transcription.text.trim();
        let end = chunk.offset + chunk.chunk_duration.max(0.0);
        if !trimmed.is_empty() {
            let segment = make_approximate_segment(chunk.offset, end, trimmed.to_string());
            texts.push(trimmed.to_string());
            segments.push(segment.clone());
            on_event(WorkerEvent::Segment {
                request_id: None,
                generation: None,
                job_id: job_id.to_string(),
                segment,
            });
        }
        if let Some(usage) = transcription.usage {
            usages.push(usage);
        }

        on_event(WorkerEvent::Progress {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
            percent: duration
                .filter(|&d| d > 0.0)
                .map(|d| (end / d * 100.0).min(99.9)),
            processed: Some(end),
            duration,
            elapsed: Some(started.elapsed().as_secs_f64()),
            speed: None,
            eta: None,
        });
    }

    let cancelled = cancel.is_cancelled();
    if !cancelled && texts.is_empty() {
        return Err(RemoteError::EmptyResponse(
            "O provedor concluiu sem retornar texto. Confira modelo, áudio e parâmetros."
                .to_string(),
        ));
    }

    let elapsed = started.elapsed().as_secs_f64();
    let usage = aggregate_usage(&usages, &profile.model, profile.protocol);

    if cancelled {
        on_event(WorkerEvent::Cancelled {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
        });
    } else {
        on_event(WorkerEvent::Complete {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
            segments: segments.clone(),
            usage: usage.clone(),
            elapsed: Some(elapsed),
            duration: known_duration,
        });
    }

    Ok(RunSummary {
        cancelled,
        segments,
        text: texts.join("\n"),
        usage,
        usages,
        elapsed,
        duration: known_duration,
        model: profile.model.clone(),
    })
}

/// Orchestrates Live WebSocket transcription for file or microphone PCM streams,
/// bridging [`LiveEvent`]s to [`WorkerEvent`]s.
pub async fn run_live<S, F>(
    profile: &EngineProfile,
    api_key: &str,
    job_id: &str,
    pcm_chunks: S,
    cancel: CancellationToken,
    config: LiveSessionConfig,
    mut on_event: F,
) -> Result<RunSummary, RemoteError>
where
    S: Stream<Item = Vec<u8>> + Unpin,
    F: FnMut(WorkerEvent),
{
    let job_id_owned = job_id.to_string();
    let live_result =
        transcribe_live(
            profile,
            api_key,
            pcm_chunks,
            cancel,
            config,
            |event| match event {
                LiveEvent::Stage(message) | LiveEvent::Partial(message) => {
                    on_event(WorkerEvent::Stage {
                        request_id: None,
                        generation: None,
                        job_id: Some(job_id_owned.clone()),
                        message,
                    });
                }
                LiveEvent::Segment(segment) => {
                    on_event(WorkerEvent::Segment {
                        request_id: None,
                        generation: None,
                        job_id: job_id_owned.clone(),
                        segment,
                    });
                }
                LiveEvent::Progress { processed, elapsed } => {
                    on_event(WorkerEvent::Progress {
                        request_id: None,
                        generation: None,
                        job_id: job_id_owned.clone(),
                        percent: None,
                        processed: Some(processed),
                        duration: None,
                        elapsed: Some(elapsed),
                        speed: None,
                        eta: None,
                    });
                }
                LiveEvent::Usage(_) => {}
            },
        )
        .await?;

    let usage = aggregate_usage(&live_result.usages, &profile.model, profile.protocol);

    if live_result.cancelled {
        on_event(WorkerEvent::Cancelled {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
        });
    } else {
        on_event(WorkerEvent::Complete {
            request_id: None,
            generation: None,
            job_id: job_id.to_string(),
            segments: live_result.segments.clone(),
            usage: usage.clone(),
            elapsed: Some(live_result.elapsed),
            duration: None,
        });
    }

    Ok(RunSummary {
        cancelled: live_result.cancelled,
        segments: live_result.segments,
        text: live_result.text,
        usage,
        usages: live_result.usages,
        elapsed: live_result.elapsed,
        duration: None,
        model: live_result.model,
    })
}

/// Runs an explicit connection test against any of the 6 protocols using the provided WAV bytes.
pub async fn test_with_wav(
    profile: &EngineProfile,
    api_key: &str,
    wav_bytes: &[u8],
) -> Result<EngineTest, RemoteError> {
    let result = test_with_wav_inner(profile, api_key, wav_bytes).await;
    result.map_err(|err| err.sanitized(api_key))
}

async fn test_with_wav_inner(
    profile: &EngineProfile,
    api_key: &str,
    wav_bytes: &[u8],
) -> Result<EngineTest, RemoteError> {
    validate_profile(profile)?;
    let started = Instant::now();

    if profile.protocol.is_live() {
        let pcm = wav_to_pcm_16k_mono(wav_bytes)?;
        let pcm_stream = stream::iter(vec![pcm]);
        let cancel = CancellationToken::new();
        let config = LiveSessionConfig {
            pace_realtime: false,
            ..LiveSessionConfig::default()
        };
        let res = transcribe_live(profile, api_key, pcm_stream, cancel, config, |_| {}).await?;
        let usage = aggregate_usage(&res.usages, &profile.model, profile.protocol);
        return Ok(EngineTest {
            text: res.text,
            elapsed: started.elapsed().as_secs_f64(),
            model: profile.model.clone(),
            usage,
        });
    }

    let res = transcribe_wav(profile, api_key, wav_bytes).await?;
    Ok(EngineTest {
        text: res.text.trim().to_string(),
        elapsed: started.elapsed().as_secs_f64(),
        model: profile.model.clone(),
        usage: res.usage,
    })
}

/// Runs an explicit connection test using the bundled `assets/benchmark.wav` clip.
pub async fn test_with_benchmark_wav(
    profile: &EngineProfile,
    api_key: &str,
) -> Result<EngineTest, RemoteError> {
    test_with_wav(profile, api_key, BENCHMARK_WAV).await
}
