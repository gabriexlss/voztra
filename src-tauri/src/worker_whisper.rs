//! Isolated `--worker whisper` NDJSON subprocess loop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;
use tracing::{info, warn};
use voztra_audio::{AudioBlockIterator, DecodeConfig, pcm16_le_to_f32};
use voztra_protocol::{WorkerCommand, WorkerEvent};
use voztra_telemetry::TelemetryCollector;
use voztra_whisper::{
    AudioBlock as WhisperAudioBlock, DownloadOptions, InferenceEvent, TranscribeConfig,
    WhisperEngine, WhisperEngineError, build_client, catalog, default_quantization, delete_model,
    download_artifact, fetch_remote_size, list_devices, logical_cpu_count, resolve_artifact,
    run_benchmark,
};

use crate::protocol_io::EventWriter;

struct ActiveMicBuffer {
    job_id: String,
    options: voztra_protocol::Options,
    samples: Vec<f32>,
    generation: Option<u64>,
    request_id: Option<String>,
}

/// Runs the isolated Whisper worker NDJSON loop over stdin/stdout.
pub async fn run(data_dir: PathBuf) -> Result<()> {
    let models_dir = data_dir.join("models");
    let _ = std::fs::create_dir_all(&models_dir);

    let writer = EventWriter::new();
    let collector = TelemetryCollector::new();
    let devices = list_devices();
    let models = catalog(&models_dir);
    let threads = logical_cpu_count();

    info!(
        models_dir = %models_dir.display(),
        devices = devices.len(),
        threads,
        "starting whisper worker"
    );

    writer.emit(&WorkerEvent::Ready {
        generation: None,
        devices,
        threads,
        cpu_name: collector.cpu_name(),
        total_ram: collector.total_ram(),
        models,
    })?;

    let engine = Arc::new(Mutex::new(WhisperEngine::new()));
    let active_cancel = Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
    let active_mic: Arc<Mutex<Option<ActiveMicBuffer>>> = Arc::new(Mutex::new(None));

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
                warn!("invalid NDJSON command in whisper worker: {err}");
                writer.emit_error(None, None, None, format!("Invalid command JSON: {err}"));
                continue;
            }
        };

        match cmd {
            WorkerCommand::Cancel { .. } => {
                active_cancel.lock().await.store(true, Ordering::SeqCst);
                *active_mic.lock().await = None;
            }
            WorkerCommand::Catalog {
                request_id,
                generation,
            } => {
                let entries = catalog(&models_dir);
                match serde_json::to_value(&entries) {
                    Ok(val) => writer.emit_response_ok(request_id, generation, Some(val)),
                    Err(err) => writer.emit_response_err(request_id, generation, err.to_string()),
                }
            }
            WorkerCommand::Metadata {
                request_id,
                generation,
                model,
                quantization,
            } => {
                let quant = quantization.unwrap_or_else(|| default_quantization(&model));
                match resolve_artifact(&model, quant) {
                    Ok(artifact) => {
                        let dl_opts = DownloadOptions::default();
                        let remote_bytes = if !artifact.custom {
                            match build_client(&dl_opts) {
                                Ok(client) => {
                                    fetch_remote_size(&client, &artifact, &dl_opts.base_url)
                                        .await
                                        .ok()
                                }
                                Err(_) => None,
                            }
                        } else {
                            None
                        };
                        let bytes = remote_bytes.unwrap_or(artifact.expected_bytes);
                        let estimated = remote_bytes.is_none() && artifact.estimated;
                        writer.emit_response_ok(
                            request_id,
                            generation,
                            Some(json!({
                                "model": artifact.model,
                                "quantization": artifact.quantization,
                                "filename": artifact.filename,
                                "bytes": bytes,
                                "estimated": estimated,
                                "custom": artifact.custom,
                            })),
                        );
                    }
                    Err(err) => writer.emit_response_err(request_id, generation, err.to_string()),
                }
            }
            WorkerCommand::Download {
                request_id,
                generation,
                model,
                quantization,
            } => {
                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel.lock().await = Arc::clone(&cancel);
                let w = writer.clone();
                let dir = models_dir.clone();
                tokio::spawn(async move {
                    let quant = quantization.unwrap_or_else(|| default_quantization(&model));
                    let artifact = match resolve_artifact(&model, quant) {
                        Ok(a) => a,
                        Err(err) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                            return;
                        }
                    };
                    let opts = DownloadOptions::default();
                    let client = match build_client(&opts) {
                        Ok(c) => c,
                        Err(err) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                            return;
                        }
                    };
                    let w_prog = w.clone();
                    let req_prog = request_id.clone();
                    let model_prog = model.clone();
                    let quant_prog = Some(artifact.quantization);
                    let res = download_artifact(
                        &client,
                        &artifact,
                        &dir,
                        &opts,
                        &cancel,
                        move |progress| {
                            let _ = w_prog.emit(&WorkerEvent::Download {
                                request_id: req_prog.clone(),
                                generation,
                                model: model_prog.clone(),
                                quantization: quant_prog,
                                percent: progress.percent,
                                message: match progress.total_bytes {
                                    Some(total) => format!(
                                        "{:.1} / {:.1} MiB",
                                        progress.downloaded_bytes as f64 / (1024.0 * 1024.0),
                                        total as f64 / (1024.0 * 1024.0)
                                    ),
                                    None => format!(
                                        "{:.1} MiB",
                                        progress.downloaded_bytes as f64 / (1024.0 * 1024.0)
                                    ),
                                },
                            });
                        },
                    )
                    .await;
                    match res {
                        Ok(path) => w.emit_response_ok(
                            request_id,
                            generation,
                            Some(json!({
                                "path": path.to_string_lossy(),
                                "model": model,
                                "quantization": artifact.quantization,
                            })),
                        ),
                        Err(err) => w.emit_response_err(request_id, generation, err.to_string()),
                    }
                });
            }
            WorkerCommand::Delete {
                request_id,
                generation,
                model,
                quantization,
            } => {
                let loaded_conflict = {
                    let guard = engine.lock().await;
                    guard.loaded_options().is_some_and(|opts| {
                        opts.model == model
                            && (quantization.is_none() || opts.quantization == quantization)
                    })
                };
                if loaded_conflict {
                    writer.emit_response_err(
                        request_id,
                        generation,
                        "Unload the model before deleting it",
                    );
                    continue;
                }
                match delete_model(&model, quantization, &models_dir) {
                    Ok(removed) => writer.emit_response_ok(
                        request_id,
                        generation,
                        Some(json!({
                            "deleted": true,
                            "removedBytes": removed,
                        })),
                    ),
                    Err(err) => writer.emit_response_err(request_id, generation, err.to_string()),
                }
            }
            WorkerCommand::Load {
                request_id,
                generation,
                options,
            } => {
                let eng = Arc::clone(&engine);
                let dir = models_dir.clone();
                let w = writer.clone();
                tokio::spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        let mut guard = eng.blocking_lock();
                        guard.load(&options, &dir)
                    })
                    .await;
                    match res {
                        Ok(Ok(loaded)) => {
                            let val = serde_json::to_value(&loaded).ok();
                            w.emit_response_ok(request_id, generation, val);
                        }
                        Ok(Err(err)) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                        }
                        Err(join_err) => {
                            w.emit_response_err(
                                request_id,
                                generation,
                                format!("load task failed: {join_err}"),
                            );
                        }
                    }
                });
            }
            WorkerCommand::Unload {
                request_id,
                generation,
            } => {
                engine.lock().await.unload();
                writer.emit_response_ok(request_id, generation, Some(json!({ "unloaded": true })));
            }
            WorkerCommand::Benchmark {
                request_id,
                generation,
            } => {
                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel.lock().await = Arc::clone(&cancel);
                let eng = Arc::clone(&engine);
                let w = writer.clone();
                tokio::spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        let guard = eng.blocking_lock();
                        run_benchmark(&guard, cancel)
                    })
                    .await;
                    match res {
                        Ok(Ok(bench)) => {
                            let val = serde_json::to_value(&bench).ok();
                            w.emit_response_ok(request_id, generation, val);
                        }
                        Ok(Err(err)) => {
                            w.emit_response_err(request_id, generation, err.to_string());
                        }
                        Err(join_err) => {
                            w.emit_response_err(
                                request_id,
                                generation,
                                format!("benchmark task failed: {join_err}"),
                            );
                        }
                    }
                });
            }
            WorkerCommand::Start {
                request_id,
                generation,
                job_id,
                audio_path,
                options,
                microphone,
                ..
            } => {
                let Some(options) = options else {
                    writer.emit_error(
                        request_id,
                        generation,
                        Some(job_id),
                        "Missing transcription options",
                    );
                    continue;
                };
                if microphone {
                    *active_mic.lock().await = Some(ActiveMicBuffer {
                        job_id,
                        options,
                        samples: Vec::new(),
                        generation,
                        request_id,
                    });
                    continue;
                }
                let Some(audio_path) = audio_path else {
                    writer.emit_error(
                        request_id,
                        generation,
                        Some(job_id),
                        "Missing audioPath for file transcription",
                    );
                    continue;
                };
                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel.lock().await = Arc::clone(&cancel);
                let eng = Arc::clone(&engine);
                let w = writer.clone();
                tokio::spawn(async move {
                    run_file_transcription(
                        eng, w, request_id, generation, job_id, audio_path, options, cancel,
                    )
                    .await;
                });
            }
            WorkerCommand::LiveFrame { job_id, audio, .. } => {
                if let Ok(bytes) = BASE64_STANDARD.decode(audio.as_bytes()) {
                    let samples = pcm16_le_to_f32(&bytes);
                    let mut mic = active_mic.lock().await;
                    if let Some(buf) = mic.as_mut()
                        && buf.job_id == job_id
                    {
                        buf.samples.extend(samples);
                    }
                }
            }
            WorkerCommand::LiveEnd { job_id, .. } => {
                let taken = {
                    let mut mic = active_mic.lock().await;
                    if mic.as_ref().is_some_and(|b| b.job_id == job_id) {
                        mic.take()
                    } else {
                        None
                    }
                };
                let Some(buf) = taken else {
                    continue;
                };
                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel.lock().await = Arc::clone(&cancel);
                let eng = Arc::clone(&engine);
                let w = writer.clone();
                tokio::spawn(async move {
                    run_mic_transcription(eng, w, buf, cancel).await;
                });
            }
            WorkerCommand::ApiModels {
                request_id,
                generation,
                ..
            }
            | WorkerCommand::ApiTest {
                request_id,
                generation,
                ..
            } => {
                writer.emit_response_err(
                    request_id,
                    generation,
                    "Remote API commands are not handled by the Whisper worker",
                );
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_file_transcription(
    engine: Arc<Mutex<WhisperEngine>>,
    writer: EventWriter,
    request_id: Option<String>,
    generation: Option<u64>,
    job_id: String,
    audio_path: String,
    options: voztra_protocol::Options,
    cancel: Arc<AtomicBool>,
) {
    let w_cb = writer.clone();
    let req_cb = request_id.clone();
    let job_cb = job_id.clone();

    let result = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let iter = AudioBlockIterator::open_with_config(&audio_path, DecodeConfig::default())
            .map_err(|e| e.to_string())?;
        let decode_err = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
        let decode_err_cb = std::rc::Rc::clone(&decode_err);
        let adapted = iter.filter_map(|item| match item {
            Ok(b) => Some(WhisperAudioBlock {
                offset: b.offset_secs,
                samples: b.samples,
                total_duration: b.total_duration_secs.unwrap_or(0.0),
            }),
            Err(err) => {
                warn!("audio decode error: {err}");
                *decode_err_cb.borrow_mut() = Some(err.to_string());
                None
            }
        });

        let guard = engine.blocking_lock();
        let config = TranscribeConfig::default();
        let outcome =
            guard.transcribe_blocks(adapted, &options, &config, cancel, |event| match event {
                InferenceEvent::Stage(message) => {
                    let _ = w_cb.emit(&WorkerEvent::Stage {
                        request_id: req_cb.clone(),
                        generation,
                        job_id: Some(job_cb.clone()),
                        message,
                    });
                }
                InferenceEvent::Progress(p) => {
                    let _ = w_cb.emit(&WorkerEvent::Progress {
                        request_id: req_cb.clone(),
                        generation,
                        job_id: job_cb.clone(),
                        percent: p.percent,
                        processed: Some(p.processed),
                        duration: Some(p.duration),
                        elapsed: Some(p.elapsed),
                        speed: Some(p.speed),
                        eta: p.eta,
                    });
                }
                InferenceEvent::Segment(segment) => {
                    let _ = w_cb.emit(&WorkerEvent::Segment {
                        request_id: req_cb.clone(),
                        generation,
                        job_id: job_cb.clone(),
                        segment,
                    });
                }
            });
        if let Some(err) = decode_err.borrow_mut().take() {
            return match outcome {
                Err(WhisperEngineError::Cancelled) => Err("__CANCELLED__".to_string()),
                _ => Err(err),
            };
        }
        outcome.map_err(|err| match err {
            WhisperEngineError::Cancelled => "__CANCELLED__".to_string(),
            other => other.to_string(),
        })
    })
    .await;

    emit_transcription_outcome(writer, request_id, generation, job_id, result);
}

async fn run_mic_transcription(
    engine: Arc<Mutex<WhisperEngine>>,
    writer: EventWriter,
    buf: ActiveMicBuffer,
    cancel: Arc<AtomicBool>,
) {
    let duration = buf.samples.len() as f64 / 16_000.0;
    let w_cb = writer.clone();
    let req_cb = buf.request_id.clone();
    let job_cb = buf.job_id.clone();
    let generation = buf.generation;

    let result = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        if buf.samples.is_empty() {
            return Err("No microphone audio captured".to_string());
        }
        let block = WhisperAudioBlock {
            offset: 0.0,
            samples: buf.samples,
            total_duration: duration,
        };
        let guard = engine.blocking_lock();
        guard
            .transcribe_blocks(
                vec![block],
                &buf.options,
                &TranscribeConfig::default(),
                cancel,
                |event| match event {
                    InferenceEvent::Stage(message) => {
                        let _ = w_cb.emit(&WorkerEvent::Stage {
                            request_id: req_cb.clone(),
                            generation,
                            job_id: Some(job_cb.clone()),
                            message,
                        });
                    }
                    InferenceEvent::Progress(p) => {
                        let _ = w_cb.emit(&WorkerEvent::Progress {
                            request_id: req_cb.clone(),
                            generation,
                            job_id: job_cb.clone(),
                            percent: p.percent,
                            processed: Some(p.processed),
                            duration: Some(p.duration),
                            elapsed: Some(p.elapsed),
                            speed: Some(p.speed),
                            eta: p.eta,
                        });
                    }
                    InferenceEvent::Segment(segment) => {
                        let _ = w_cb.emit(&WorkerEvent::Segment {
                            request_id: req_cb.clone(),
                            generation,
                            job_id: job_cb.clone(),
                            segment,
                        });
                    }
                },
            )
            .map_err(|err| match err {
                WhisperEngineError::Cancelled => "__CANCELLED__".to_string(),
                other => other.to_string(),
            })
    })
    .await;

    emit_transcription_outcome(writer, buf.request_id, buf.generation, buf.job_id, result);
}

fn emit_transcription_outcome(
    writer: EventWriter,
    request_id: Option<String>,
    generation: Option<u64>,
    job_id: String,
    result: std::result::Result<
        std::result::Result<voztra_whisper::TranscriptionSummary, String>,
        tokio::task::JoinError,
    >,
) {
    match result {
        Ok(Ok(summary)) => {
            let _ = writer.emit(&WorkerEvent::Complete {
                request_id,
                generation,
                job_id,
                segments: summary.segments,
                usage: None,
                elapsed: Some(summary.elapsed),
                duration: Some(summary.duration),
            });
        }
        Ok(Err(msg)) if msg == "__CANCELLED__" => {
            let _ = writer.emit(&WorkerEvent::Cancelled {
                request_id,
                generation,
                job_id,
            });
        }
        Ok(Err(msg)) => {
            writer.emit_error(request_id, generation, Some(job_id), msg);
        }
        Err(join_err) => {
            writer.emit_error(
                request_id,
                generation,
                Some(job_id),
                format!("transcription task failed: {join_err}"),
            );
        }
    }
}
