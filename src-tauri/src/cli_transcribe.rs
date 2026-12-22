//! Headless `voztra transcribe` runner executed without GTK/WebView initialization.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use anyhow::{Context as _, Result, bail};
use futures_util::Stream;
use tokio::sync::mpsc;
use voztra_audio::{AudioBlockIterator, DecodeConfig, encode_wav_16khz_mono, f32_to_pcm16_le};
use voztra_protocol::{
    DeviceKind, EngineProfile, ModelQuantization, Options, Segment, WorkerEvent,
};
use voztra_remote::{
    AudioChunk, CancellationToken, LiveSessionConfig, run_chunked_http, run_live, sanitize_error,
};
use voztra_storage::{
    AppSettings, DataPaths, ProfileStore, SettingsStore, serialize_transcript, write_atomic,
};
use voztra_whisper::{
    AudioBlock as WhisperAudioBlock, DownloadOptions, InferenceEvent, TranscribeConfig,
    WhisperEngine, WhisperEngineError, build_client, default_quantization, download_artifact,
    list_devices, local_model_path, logical_cpu_count, resolve_artifact,
};

use crate::cli::{DeviceArg, TranscribeArgs, parse_quantization};

const WHISPER_ENGINE_ID: &str = "whisper";
const CLI_JOB_ID: &str = "cli-job";

struct UnboundedReceiverStream {
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Stream for UnboundedReceiverStream {
    type Item = Vec<u8>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// Runs headless transcription for `args`, writing output to `--output` or `stdout`
/// and progress/errors strictly to `stderr`.
pub async fn run(args: TranscribeArgs, data_dir: PathBuf) -> Result<()> {
    validate_input_file(&args.input)?;

    let paths = DataPaths {
        root: data_dir,
        portable: false,
        legacy_root: None,
    };

    let engine_id = args
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(WHISPER_ENGINE_ID);

    let segments = if engine_id.eq_ignore_ascii_case(WHISPER_ENGINE_ID) {
        let settings = load_settings(&paths)?;
        run_whisper(&args, &paths, &settings).await?
    } else {
        run_remote(&args, &paths, engine_id).await?
    };

    let serialized = serialize_transcript(&segments, args.format)
        .with_context(|| format!("failed to format transcript as '{}'", args.format))?;

    match &args.output {
        Some(out_path) => {
            write_atomic(out_path, &serialized).with_context(|| {
                format!(
                    "failed to write transcript to '{}'",
                    out_path.to_string_lossy()
                )
            })?;
            if !args.quiet {
                eprintln!("Saved {} transcript to {}", args.format, out_path.display());
            }
        }
        None => {
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(serialized.as_bytes())
                .context("failed to write transcript to stdout")?;
            stdout.flush().context("failed to flush stdout")?;
        }
    }

    Ok(())
}

fn validate_input_file(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("input file not found: '{}'", path.display());
    }
    if !path.is_file() {
        bail!("input path is not a regular file: '{}'", path.display());
    }
    Ok(())
}

fn load_settings(paths: &DataPaths) -> Result<AppSettings> {
    let store = SettingsStore::open(paths.settings_file()).with_context(|| {
        format!(
            "failed to read settings from '{}'",
            paths.settings_file().display()
        )
    })?;
    Ok(store.settings().clone())
}

fn resolve_quantization_option(
    cli_quant: Option<ModelQuantization>,
    settings: &AppSettings,
    model: &voztra_protocol::ModelId,
) -> ModelQuantization {
    if let Some(q) = cli_quant {
        return q;
    }
    if let Some(q) = settings.default_options.quantization {
        return q;
    }
    let ct = settings.default_options.compute_type.trim();
    if !ct.is_empty()
        && !ct.eq_ignore_ascii_case("auto")
        && let Ok(q) = parse_quantization(ct)
    {
        return q;
    }
    default_quantization(model)
}

fn resolve_device_string(cli_device: Option<DeviceArg>, settings: &AppSettings) -> Result<String> {
    match cli_device {
        Some(DeviceArg::Cpu) => Ok("cpu".to_string()),
        Some(DeviceArg::Gpu(idx)) => Ok(format!("vulkan:{idx}")),
        Some(DeviceArg::Auto) => Ok(pick_auto_device()),
        None => {
            let configured = settings.default_options.device.trim();
            if configured.is_empty() {
                return Ok("cpu".to_string());
            }
            match DeviceArg::parse(configured)? {
                DeviceArg::Auto => Ok(pick_auto_device()),
                DeviceArg::Cpu => Ok("cpu".to_string()),
                DeviceArg::Gpu(idx) => Ok(format!("vulkan:{idx}")),
            }
        }
    }
}

fn pick_auto_device() -> String {
    list_devices()
        .into_iter()
        .find(|d| d.kind == DeviceKind::Gpu)
        .map(|d| d.id)
        .unwrap_or_else(|| "cpu".to_string())
}

async fn run_whisper(
    args: &TranscribeArgs,
    paths: &DataPaths,
    settings: &AppSettings,
) -> Result<Vec<Segment>> {
    let model = args
        .model
        .clone()
        .unwrap_or_else(|| settings.default_options.model.clone());
    let requested_quant = resolve_quantization_option(args.quant, settings, &model);
    let artifact = resolve_artifact(&model, requested_quant)
        .map_err(|err| anyhow::anyhow!("invalid model configuration: {err}"))?;

    let device = resolve_device_string(args.device, settings)?;
    let max_threads = logical_cpu_count();
    let threads = match args.threads {
        Some(explicit) => explicit,
        None => settings.default_options.threads.clamp(1, max_threads),
    };
    let language = args
        .language
        .clone()
        .unwrap_or_else(|| settings.default_options.language.clone());
    let vad = args.vad.unwrap_or(settings.default_options.vad);

    let models_dir = paths.root.join("models");
    let cancel = Arc::new(AtomicBool::new(false));
    let _ctrl_c = AbortOnDrop(spawn_whisper_cancel_listener(Arc::clone(&cancel)));

    let installed = local_model_path(&model, Some(artifact.quantization), &models_dir)
        .map_err(|err| anyhow::anyhow!("failed to inspect local model cache: {err}"))?;

    if installed.is_none() {
        if !args.download {
            if artifact.custom {
                bail!(
                    "custom model '{}' (file '{}') is not installed locally in '{}/custom'. Place the GGML .bin file there and try again.",
                    model,
                    artifact.filename,
                    models_dir.display()
                );
            }
            bail!(
                "model '{}' ({}, file '{}') is not installed locally in '{}'. Re-run with --download to fetch it, or download it in the Voztra desktop app.",
                model,
                artifact.quantization,
                artifact.filename,
                models_dir.display()
            );
        }
        if artifact.custom {
            bail!(
                "custom model '{}' cannot be downloaded automatically; place '{}' in '{}/custom'",
                model,
                artifact.filename,
                models_dir.display()
            );
        }

        std::fs::create_dir_all(&models_dir).with_context(|| {
            format!(
                "failed to create models directory '{}'",
                models_dir.display()
            )
        })?;
        let dl_opts = DownloadOptions::default();
        let client = build_client(&dl_opts).context("failed to initialize download client")?;
        let quiet = args.quiet;
        if !quiet {
            eprintln!(
                "Downloading model '{}' ({}, {}) into '{}'...",
                model,
                artifact.quantization,
                artifact.filename,
                models_dir.display()
            );
        }
        let mut last_bucket: i32 = -1;
        download_artifact(
            &client,
            &artifact,
            &models_dir,
            &dl_opts,
            &cancel,
            move |progress| {
                if quiet {
                    return;
                }
                let bucket = (progress.percent / 10.0).floor() as i32;
                if bucket > last_bucket || (progress.percent >= 100.0 && last_bucket < 10) {
                    last_bucket = if progress.percent >= 100.0 {
                        bucket.max(10)
                    } else {
                        bucket
                    };
                    match progress.total_bytes {
                        Some(total) => eprintln!(
                            "Download: {:.0}% ({:.1} / {:.1} MiB)",
                            progress.percent,
                            progress.downloaded_bytes as f64 / (1024.0 * 1024.0),
                            total as f64 / (1024.0 * 1024.0)
                        ),
                        None => eprintln!(
                            "Download: {:.1} MiB",
                            progress.downloaded_bytes as f64 / (1024.0 * 1024.0)
                        ),
                    }
                }
            },
        )
        .await
        .map_err(|err| anyhow::anyhow!("failed to download model '{}': {err}", model))?;
    }

    let options = Options {
        model: model.clone(),
        device: device.clone(),
        compute_type: artifact.quantization.as_str().to_string(),
        quantization: Some(artifact.quantization),
        language,
        threads,
        vad,
    };

    let input_path = args.input.clone();
    let quiet = args.quiet;

    if !quiet {
        eprintln!(
            "Loading model '{}' ({}) on {} ({} threads)...",
            options.model, artifact.quantization, options.device, options.threads
        );
    }

    let summary = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut engine = WhisperEngine::new();
        engine
            .load(&options, &models_dir)
            .map_err(|err| err.to_string())?;

        let iter = AudioBlockIterator::open_with_config(&input_path, DecodeConfig::default())
            .map_err(|err| err.to_string())?;
        let adapted = iter.filter_map(|item| match item {
            Ok(b) => Some(WhisperAudioBlock {
                offset: b.offset_secs,
                samples: b.samples,
                total_duration: b.total_duration_secs.unwrap_or(0.0),
            }),
            Err(err) => {
                if !quiet {
                    eprintln!("Warning: audio decode error: {err}");
                }
                None
            }
        });

        let mut last_stage = String::new();
        let mut last_bucket: i32 = -1;
        let result = engine
            .transcribe_blocks(
                adapted,
                &options,
                &TranscribeConfig::default(),
                cancel,
                |event| {
                    if quiet {
                        return;
                    }
                    match event {
                        InferenceEvent::Stage(stage) => {
                            if stage != last_stage {
                                eprintln!("{stage}...");
                                last_stage = stage;
                            }
                        }
                        InferenceEvent::Progress(p) => {
                            if let Some(percent) = p.percent {
                                let bucket = (percent / 10.0).floor() as i32;
                                if bucket > last_bucket || (percent >= 100.0 && last_bucket < 10) {
                                    last_bucket = if percent >= 100.0 {
                                        bucket.max(10)
                                    } else {
                                        bucket
                                    };
                                    eprintln!("Progress: {percent:.0}%");
                                }
                            }
                        }
                        InferenceEvent::Segment(_) => {}
                    }
                },
            )
            .map_err(|err| match err {
                WhisperEngineError::Cancelled => "transcription cancelled".to_string(),
                other => other.to_string(),
            });
        engine.unload();
        result
    })
    .await
    .context("whisper transcription task failed")?
    .map_err(|msg| anyhow::anyhow!("{msg}"))?;

    if !args.quiet {
        eprintln!(
            "Done: {} segments in {:.2}s (audio {:.2}s)",
            summary.segments.len(),
            summary.elapsed,
            summary.duration
        );
    }

    Ok(summary.segments)
}

async fn run_remote(
    args: &TranscribeArgs,
    paths: &DataPaths,
    profile_id: &str,
) -> Result<Vec<Segment>> {
    if !args.quiet {
        warn_ignored_local_flags(args);
    }

    let store = ProfileStore::open_with_keyring(paths.engines_file()).with_context(|| {
        format!(
            "failed to open engine profiles at '{}'",
            paths.engines_file().display()
        )
    })?;
    let (profile, api_key) = store
        .credentials(profile_id)
        .map_err(|err| anyhow::anyhow!("failed to load engine profile '{profile_id}': {err}"))?;

    let cancel = CancellationToken::new();
    let _ctrl_c = AbortOnDrop(spawn_remote_cancel_listener(cancel.clone()));

    let result = if profile.protocol.is_live() {
        run_remote_live(args, &profile, &api_key, cancel).await
    } else {
        run_remote_http(args, &profile, &api_key, cancel).await
    };

    // Defense-in-depth: ensure API key never appears in any returned error message.
    result.map_err(|err| anyhow::anyhow!("{}", sanitize_error(&err.to_string(), &api_key)))
}

fn warn_ignored_local_flags(args: &TranscribeArgs) {
    let mut ignored = Vec::new();
    if args.model.is_some() {
        ignored.push("--model");
    }
    if args.quant.is_some() {
        ignored.push("--quant");
    }
    if args.device.is_some() {
        ignored.push("--device");
    }
    if args.threads.is_some() {
        ignored.push("--threads");
    }
    if args.vad.is_some() {
        ignored.push("--vad/--no-vad");
    }
    if args.language.is_some() {
        ignored.push("--language");
    }
    if args.download {
        ignored.push("--download");
    }
    if !ignored.is_empty() {
        eprintln!(
            "Note: ignoring local Whisper options ({}) when using remote engine profile.",
            ignored.join(", ")
        );
    }
}

async fn run_remote_http(
    args: &TranscribeArgs,
    profile: &EngineProfile,
    api_key: &str,
    cancel: CancellationToken,
) -> Result<Vec<Segment>> {
    let input_path = args.input.clone();
    let chunk_seconds = f64::from(profile.chunk_seconds.clamp(5, 300));

    let chunks =
        tokio::task::spawn_blocking(move || -> std::result::Result<Vec<AudioChunk>, String> {
            let cfg = DecodeConfig {
                block_seconds: chunk_seconds,
                overlap_secs: 0.0,
                target_sample_rate: 16_000,
            };
            let iter = AudioBlockIterator::open_with_config(&input_path, cfg)
                .map_err(|err| err.to_string())?;
            let mut chunks = Vec::new();
            for block in iter {
                let block = block.map_err(|err| err.to_string())?;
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
        .await
        .context("audio decode task failed")?
        .map_err(|msg| anyhow::anyhow!("{msg}"))?;

    if chunks.is_empty() {
        bail!("audio stream decoded zero samples");
    }

    if !args.quiet {
        eprintln!(
            "Transcribing via remote engine '{}' ({}, {} chunk(s))...",
            profile.name,
            profile.model,
            chunks.len()
        );
    }

    let quiet = args.quiet;
    let mut last_stage = String::new();
    let summary = run_chunked_http(profile, api_key, CLI_JOB_ID, chunks, cancel, |event| {
        log_remote_event(event, quiet, &mut last_stage);
    })
    .await
    .map_err(|err| anyhow::anyhow!("{err}"))?;

    if summary.cancelled {
        bail!("transcription cancelled");
    }

    if !args.quiet {
        eprintln!(
            "Done: {} segments in {:.2}s",
            summary.segments.len(),
            summary.elapsed
        );
    }

    Ok(summary.segments)
}

async fn run_remote_live(
    args: &TranscribeArgs,
    profile: &EngineProfile,
    api_key: &str,
    cancel: CancellationToken,
) -> Result<Vec<Segment>> {
    let (tx, rx) = mpsc::unbounded_channel();
    let decode_path = args.input.clone();
    let decode_task = tokio::task::spawn_blocking(move || -> std::result::Result<(), String> {
        let iter = AudioBlockIterator::open_with_config(&decode_path, DecodeConfig::for_live())
            .map_err(|err| err.to_string())?;
        for block in iter {
            let block = block.map_err(|err| err.to_string())?;
            let pcm = f32_to_pcm16_le(&block.samples);
            if tx.send(pcm).is_err() {
                break;
            }
        }
        Ok(())
    });

    if !args.quiet {
        eprintln!(
            "Transcribing via live remote engine '{}' ({})...",
            profile.name, profile.model
        );
    }

    let stream = UnboundedReceiverStream { rx };
    let config = LiveSessionConfig {
        pace_realtime: false,
        ..LiveSessionConfig::default()
    };
    let quiet = args.quiet;
    let mut last_stage = String::new();
    let summary = run_live(
        profile,
        api_key,
        CLI_JOB_ID,
        stream,
        cancel,
        config,
        |event| {
            log_remote_event(event, quiet, &mut last_stage);
        },
    )
    .await
    .map_err(|err| anyhow::anyhow!("{err}"))?;

    let decode_res = decode_task.await.context("audio decode task failed")?;
    if let Err(msg) = decode_res {
        bail!("{msg}");
    }
    if summary.cancelled {
        bail!("transcription cancelled");
    }

    if !args.quiet {
        eprintln!(
            "Done: {} segments in {:.2}s",
            summary.segments.len(),
            summary.elapsed
        );
    }

    Ok(summary.segments)
}

fn log_remote_event(event: WorkerEvent, quiet: bool, last_stage: &mut String) {
    if quiet {
        return;
    }
    match event {
        WorkerEvent::Stage { message, .. } => {
            if message != *last_stage {
                eprintln!("{message}");
                *last_stage = message;
            }
        }
        WorkerEvent::Progress {
            percent: Some(pct), ..
        } => {
            eprintln!("Progress: {pct:.0}%");
        }
        _ => {}
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn spawn_whisper_cancel_listener(cancel: Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel.store(true, Ordering::SeqCst);
        }
    })
}

fn spawn_remote_cancel_listener(cancel: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel.cancel();
        }
    })
}
