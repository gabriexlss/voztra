//! Isolated `--worker api` NDJSON subprocess loop for remote HTTP & Live WebSocket providers.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::Stream;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{Mutex, mpsc};
use tracing::{info, warn};
use voztra_audio::{AudioBlockIterator, DecodeConfig, encode_wav_16khz_mono, f32_to_pcm16_le};
use voztra_protocol::{EngineProfile, WorkerCommand, WorkerEvent};
use voztra_remote::{
    AudioChunk, CancellationToken, LiveSessionConfig, list_models, run_chunked_http, run_live,
    test_with_benchmark_wav,
};
use voztra_telemetry::TelemetryCollector;

use crate::protocol_io::EventWriter;

struct UnboundedReceiverStream {
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Stream for UnboundedReceiverStream {
    type Item = Vec<u8>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

struct LiveMicFeed {
    job_id: String,
    tx: mpsc::UnboundedSender<Vec<u8>>,
}

/// Runs the isolated remote API worker NDJSON loop over stdin/stdout.
pub async fn run(_data_dir: PathBuf) -> Result<()> {
    let writer = EventWriter::new();
    let collector = TelemetryCollector::new();

    info!("starting api worker");

    writer.emit(&WorkerEvent::Ready {
        generation: None,
        devices: Vec::new(),
        threads: collector.logical_cores() as u32,
        cpu_name: collector.cpu_name(),
        total_ram: collector.total_ram(),
        models: Vec::new(),
    })?;

    let active_cancel = Arc::new(Mutex::new(CancellationToken::new()));
    let active_mic: Arc<Mutex<Option<LiveMicFeed>>> = Arc::new(Mutex::new(None));

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd: WorkerCommand = match serde_json::from_str(trimmed) {
            Ok(c) => c,
            Err(err) => {
                warn!("invalid NDJSON command in api worker: {err}");
                writer.emit_error(None, None, None, format!("Invalid command JSON: {err}"));
                continue;
            }
        };

        match cmd {
            WorkerCommand::Cancel { .. } => {
                active_cancel.lock().await.cancel();
                *active_mic.lock().await = None;
            }
            WorkerCommand::ApiModels {
                request_id,
                generation,
                profile,
                api_key,
            } => {
                let w = writer.clone();
                let key = api_key.unwrap_or_default();
                tokio::spawn(async move {
                    match list_models(&profile, &key).await {
                        Ok(models) => {
                            let _ = w.emit(&WorkerEvent::ApiModelsResult {
                                request_id,
                                generation,
                                models,
                            });
                        }
                        Err(err) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                        }
                    }
                });
            }
            WorkerCommand::ApiTest {
                request_id,
                generation,
                profile,
                api_key,
            } => {
                let w = writer.clone();
                let key = api_key.unwrap_or_default();
                tokio::spawn(async move {
                    match test_with_benchmark_wav(&profile, &key).await {
                        Ok(test) => {
                            let _ = w.emit(&WorkerEvent::ApiTestResult {
                                request_id,
                                generation,
                                test,
                            });
                        }
                        Err(err) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                        }
                    }
                });
            }
            WorkerCommand::Start {
                request_id,
                generation,
                job_id,
                audio_path,
                profile,
                api_key,
                microphone,
                ..
            } => {
                let Some(profile) = profile else {
                    writer.emit_error(
                        request_id,
                        generation,
                        Some(job_id),
                        "Missing engine profile for API transcription",
                    );
                    continue;
                };
                let key = api_key.unwrap_or_default();
                let cancel = CancellationToken::new();
                *active_cancel.lock().await = cancel.clone();

                if microphone {
                    if !profile.protocol.is_live() {
                        writer.emit_error(
                            request_id,
                            generation,
                            Some(job_id),
                            "Selected protocol does not support live microphone streaming",
                        );
                        continue;
                    }
                    let (tx, rx) = mpsc::unbounded_channel();
                    *active_mic.lock().await = Some(LiveMicFeed {
                        job_id: job_id.clone(),
                        tx,
                    });
                    let w = writer.clone();
                    tokio::spawn(async move {
                        let stream = UnboundedReceiverStream { rx };
                        let config = LiveSessionConfig {
                            pace_realtime: false,
                            ..LiveSessionConfig::default()
                        };
                        let res = run_live(&profile, &key, &job_id, stream, cancel, config, |ev| {
                            let _ = w.emit(&tag_event(ev, &request_id, generation));
                        })
                        .await;
                        if let Err(err) = res {
                            w.emit_error(request_id, generation, Some(job_id), err.to_string());
                        }
                    });
                    continue;
                }

                let Some(audio_path) = audio_path else {
                    writer.emit_error(
                        request_id,
                        generation,
                        Some(job_id),
                        "Missing audioPath for remote transcription",
                    );
                    continue;
                };
                let w = writer.clone();
                tokio::spawn(async move {
                    run_remote_file(
                        w, request_id, generation, job_id, audio_path, profile, key, cancel,
                    )
                    .await;
                });
            }
            WorkerCommand::LiveFrame { job_id, audio, .. } => {
                if let Ok(bytes) = BASE64_STANDARD.decode(audio.as_bytes()) {
                    let guard = active_mic.lock().await;
                    if let Some(feed) = guard.as_ref()
                        && feed.job_id == job_id
                    {
                        let _ = feed.tx.send(bytes);
                    }
                }
            }
            WorkerCommand::LiveEnd { job_id, .. } => {
                let mut guard = active_mic.lock().await;
                if guard.as_ref().is_some_and(|f| f.job_id == job_id) {
                    *guard = None;
                }
            }
            WorkerCommand::Catalog {
                request_id,
                generation,
            }
            | WorkerCommand::Metadata {
                request_id,
                generation,
                ..
            }
            | WorkerCommand::Download {
                request_id,
                generation,
                ..
            }
            | WorkerCommand::Delete {
                request_id,
                generation,
                ..
            }
            | WorkerCommand::Load {
                request_id,
                generation,
                ..
            }
            | WorkerCommand::Unload {
                request_id,
                generation,
            }
            | WorkerCommand::Benchmark {
                request_id,
                generation,
            } => {
                writer.emit_response_err(
                    request_id,
                    generation,
                    "Local Whisper commands are not handled by the API worker",
                );
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_remote_file(
    writer: EventWriter,
    request_id: Option<String>,
    generation: Option<u64>,
    job_id: String,
    audio_path: String,
    profile: EngineProfile,
    api_key: String,
    cancel: CancellationToken,
) {
    if profile.protocol.is_live() {
        let (tx, rx) = mpsc::unbounded_channel();
        let decode_path = audio_path.clone();
        let decode_task =
            tokio::task::spawn_blocking(move || -> std::result::Result<(), String> {
                let iter =
                    AudioBlockIterator::open_with_config(&decode_path, DecodeConfig::for_live())
                        .map_err(|e| e.to_string())?;
                for block in iter {
                    let block = block.map_err(|e| e.to_string())?;
                    let pcm = f32_to_pcm16_le(&block.samples);
                    if tx.send(pcm).is_err() {
                        break;
                    }
                }
                Ok(())
            });

        let stream = UnboundedReceiverStream { rx };
        let config = LiveSessionConfig {
            pace_realtime: false,
            ..LiveSessionConfig::default()
        };
        let mut deferred_complete: Option<WorkerEvent> = None;
        let res = run_live(&profile, &api_key, &job_id, stream, cancel, config, |ev| {
            let tagged = tag_event(ev, &request_id, generation);
            if matches!(tagged, WorkerEvent::Complete { .. }) {
                deferred_complete = Some(tagged);
            } else {
                let _ = writer.emit(&tagged);
            }
        })
        .await;
        let decode_res = decode_task.await;
        match (res, decode_res) {
            (Err(err), _) => {
                writer.emit_error(request_id, generation, Some(job_id), err.to_string());
            }
            (Ok(summary), Ok(Err(msg))) if !summary.cancelled => {
                writer.emit_error(request_id, generation, Some(job_id), msg);
            }
            (Ok(summary), Err(join_err)) if !summary.cancelled => {
                writer.emit_error(
                    request_id,
                    generation,
                    Some(job_id),
                    format!("audio decode task failed: {join_err}"),
                );
            }
            (Ok(_), _) => {
                if let Some(ev) = deferred_complete {
                    let _ = writer.emit(&ev);
                }
            }
        }
        return;
    }

    let chunk_seconds = f64::from(profile.chunk_seconds.clamp(5, 300));
    let decode_res =
        tokio::task::spawn_blocking(move || -> std::result::Result<Vec<AudioChunk>, String> {
            let cfg = DecodeConfig {
                block_seconds: chunk_seconds,
                overlap_secs: 0.0,
                target_sample_rate: 16_000,
            };
            let iter = AudioBlockIterator::open_with_config(&audio_path, cfg)
                .map_err(|e| e.to_string())?;
            let mut chunks = Vec::new();
            for block in iter {
                let block = block.map_err(|e| e.to_string())?;
                let wav_bytes = encode_wav_16khz_mono(&block.samples);
                chunks.push(AudioChunk {
                    offset: block.offset_secs,
                    wav_bytes,
                    chunk_duration: block.duration_secs,
                    total_duration: block.total_duration_secs,
                });
            }
            Ok(chunks)
        })
        .await;

    let chunks = match decode_res {
        Ok(Ok(c)) => c,
        Ok(Err(msg)) => {
            writer.emit_error(request_id, generation, Some(job_id), msg);
            return;
        }
        Err(join_err) => {
            writer.emit_error(
                request_id,
                generation,
                Some(job_id),
                format!("audio decode task failed: {join_err}"),
            );
            return;
        }
    };

    if chunks.is_empty() {
        writer.emit_error(
            request_id,
            generation,
            Some(job_id),
            "Audio stream decoded zero samples",
        );
        return;
    }

    let res = run_chunked_http(&profile, &api_key, &job_id, chunks, cancel, |ev| {
        let _ = writer.emit(&tag_event(ev, &request_id, generation));
    })
    .await;
    if let Err(err) = res {
        writer.emit_error(request_id, generation, Some(job_id), err.to_string());
    }
}

fn tag_event(
    mut event: WorkerEvent,
    req_id: &Option<String>,
    target_gen: Option<u64>,
) -> WorkerEvent {
    match &mut event {
        WorkerEvent::Ready { generation, .. } | WorkerEvent::Metrics { generation, .. } => {
            *generation = target_gen;
        }
        WorkerEvent::Response {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Stage {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Segment {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Progress {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Download {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Complete {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Cancelled {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::Error {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::ApiModelsResult {
            request_id,
            generation,
            ..
        }
        | WorkerEvent::ApiTestResult {
            request_id,
            generation,
            ..
        } => {
            if request_id.is_none() {
                *request_id = req_id.clone();
            }
            *generation = target_gen;
        }
    }
    event
}
