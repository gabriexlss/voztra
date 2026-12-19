//! Integration and unit tests for `voztra-whisper`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voztra_protocol::{DeviceKind, ModelId, ModelQuantization, Options};
use voztra_whisper::{
    BUNDLED_BENCHMARK_WAV, CUSTOM_MODELS_DIR, DEFAULT_HF_BASE_URL, DeviceTarget, DownloadOptions,
    ProgressTracker, SAMPLE_RATE, VadConfig, WhisperEngine, WhisperEngineError,
    available_quantizations, build_client, catalog, compute_sha256, decode_wav_to_16k_mono,
    default_quantization, delete_model, detect_speech_spans, download_artifact,
    download_url_to_path, exact_artifact, fetch_remote_size_url, list_devices, local_model_path,
    logical_cpu_count, resolve_artifact, restore_timestamp, tail_chars, validate_custom_model_name,
    validate_safe_file_path,
};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "voztra-whisper-test-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn catalog_resolves_all_builtin_models_and_quantizations() {
    for model in ModelId::BUILTIN {
        let available = available_quantizations(&model);
        assert!(!available.is_empty(), "{model} should have artifacts");
        for pair in available.windows(2) {
            assert!(
                pair[0].weight_rank() < pair[1].weight_rank(),
                "{model} quantizations must be ordered lightest to heaviest"
            );
        }
        for quant in ModelQuantization::ALL {
            let artifact = resolve_artifact(&model, quant).expect("resolve tier");
            assert!(available.contains(&artifact.quantization));
            let url = artifact
                .download_url(DEFAULT_HF_BASE_URL)
                .expect("built-in URL");
            assert!(url.starts_with(DEFAULT_HF_BASE_URL));
            assert!(url.ends_with(".bin"));
        }
    }

    assert_eq!(
        exact_artifact(&ModelId::Small, ModelQuantization::Q5_1)
            .unwrap()
            .filename,
        "ggml-small-q5_1.bin"
    );
    assert_eq!(
        exact_artifact(&ModelId::Small, ModelQuantization::Q8_0)
            .unwrap()
            .filename,
        "ggml-small-q8_0.bin"
    );
    assert_eq!(
        exact_artifact(&ModelId::Small, ModelQuantization::F16)
            .unwrap()
            .filename,
        "ggml-small.bin"
    );
    assert_eq!(
        exact_artifact(&ModelId::Turbo, ModelQuantization::Q8_0)
            .unwrap()
            .filename,
        "ggml-large-v3-turbo-q8_0.bin"
    );
    assert_eq!(
        exact_artifact(&ModelId::Turbo, ModelQuantization::F16)
            .unwrap()
            .filename,
        "ggml-large-v3-turbo.bin"
    );
    // Missing exact tiers map gracefully without 404 filenames.
    assert!(exact_artifact(&ModelId::Small, ModelQuantization::Q4_0).is_none());
    assert_eq!(
        resolve_artifact(&ModelId::Small, ModelQuantization::Q4_0)
            .unwrap()
            .filename,
        "ggml-small-q5_1.bin"
    );
    // LargeV3 has Q5_0 (rank 1) and F16 (rank 4); Q8_0 (rank 3) is closest to F16.
    assert_eq!(
        resolve_artifact(&ModelId::LargeV3, ModelQuantization::Q8_0)
            .unwrap()
            .quantization,
        ModelQuantization::F16
    );
    // Turbo has Q5_0 (rank 1) and Q8_0 (rank 3); tie for Q5_1 (rank 2) favors lighter Q5_0.
    assert_eq!(
        resolve_artifact(&ModelId::Turbo, ModelQuantization::Q5_1)
            .unwrap()
            .quantization,
        ModelQuantization::Q5_0
    );
    assert_eq!(
        default_quantization(&ModelId::LargeV1),
        ModelQuantization::F16
    );
}

#[test]
fn rejects_path_traversal_and_unsafe_custom_names() {
    let tmp = TempDir::new("security");

    for bad in [
        "../evil.bin",
        "subdir/model.bin",
        "dir\\model.bin",
        ".hidden.bin",
        "bad\0name.bin",
        "",
        "   ",
        "model with spaces.bin",
    ] {
        assert!(
            validate_custom_model_name(bad).is_err(),
            "expected '{bad}' to be rejected"
        );
    }

    assert_eq!(
        validate_custom_model_name("my-custom_v1").unwrap(),
        "my-custom_v1.bin"
    );
    assert!(validate_safe_file_path(tmp.path(), "../escape.bin").is_err());
    assert!(validate_safe_file_path(tmp.path(), "sub/file.bin").is_err());
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_deduplicates_hardlinks() {
    use std::os::unix::fs::symlink;
    use voztra_whisper::occupied_bytes;

    let tmp = TempDir::new("links");
    let outside = TempDir::new("outside");
    let outside_file = outside.path().join("ggml-tiny.bin");
    fs::write(&outside_file, vec![0x42u8; 2048]).unwrap();

    let symlink_target = tmp.path().join("ggml-tiny.bin");
    symlink(&outside_file, &symlink_target).unwrap();

    assert!(matches!(
        local_model_path(&ModelId::Tiny, Some(ModelQuantization::F16), tmp.path()),
        Err(WhisperEngineError::UnsafePath { .. })
    ));
    assert!(matches!(
        delete_model(&ModelId::Tiny, Some(ModelQuantization::F16), tmp.path()),
        Err(WhisperEngineError::UnsafePath { .. })
    ));
    assert_eq!(occupied_bytes(tmp.path()), 0);

    fs::remove_file(&symlink_target).unwrap();

    // Hardlink deduplication.
    let real_file = tmp.path().join("ggml-tiny-q8_0.bin");
    let hardlink_file = tmp.path().join("ggml-tiny-q5_1.bin");
    fs::write(&real_file, vec![0x11u8; 4096]).unwrap();
    fs::hard_link(&real_file, &hardlink_file).unwrap();

    assert_eq!(occupied_bytes(tmp.path()), 4096);
    let entries = catalog(tmp.path());
    let tiny = entries.iter().find(|e| e.id == ModelId::Tiny).unwrap();
    assert!(tiny.installed);
    assert_eq!(tiny.bytes, 4096);
}

#[test]
fn catalog_reports_installed_partial_and_custom_models() {
    let tmp = TempDir::new("catalog-state");

    fs::write(tmp.path().join("ggml-base-q8_0.bin"), vec![1u8; 1024]).unwrap();
    fs::write(tmp.path().join("ggml-small-q5_1.bin.part"), vec![2u8; 512]).unwrap();

    let custom_dir = tmp.path().join(CUSTOM_MODELS_DIR);
    fs::create_dir_all(&custom_dir).unwrap();
    fs::write(custom_dir.join("ptbr-ft.bin"), vec![3u8; 2048]).unwrap();

    let entries = catalog(tmp.path());

    let base = entries.iter().find(|e| e.id == ModelId::Base).unwrap();
    assert!(base.installed);
    assert!(!base.partial);
    assert_eq!(base.bytes, 1024);

    let small = entries.iter().find(|e| e.id == ModelId::Small).unwrap();
    assert!(!small.installed);
    assert!(small.partial);
    assert_eq!(small.bytes, 512);

    let custom = entries
        .iter()
        .find(|e| e.id == ModelId::Custom("ptbr-ft.bin".to_string()))
        .unwrap();
    assert!(custom.custom);
    assert!(custom.installed);
    assert_eq!(custom.bytes, 2048);

    let removed = delete_model(&ModelId::Small, Some(ModelQuantization::Q5_1), tmp.path()).unwrap();
    assert_eq!(removed, 512);
    assert!(!tmp.path().join("ggml-small-q5_1.bin.part").exists());
}

async fn spawn_mock_range_server(payload: Arc<Vec<u8>>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let data = Arc::clone(&payload);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let method = first_line.split_whitespace().next().unwrap_or("GET");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                if path == "/missing.bin" {
                    let resp =
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = socket.write_all(resp.as_bytes()).await;
                    return;
                }

                let total = data.len();
                if method == "HEAD" {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    return;
                }

                let range_start = req.lines().find_map(|line| {
                    let lower = line.to_ascii_lowercase();
                    let rest = lower.strip_prefix("range: bytes=")?;
                    let start_str = rest.split('-').next()?.trim();
                    start_str.parse::<usize>().ok()
                });

                match range_start {
                    Some(start) if start >= total => {
                        let resp = format!(
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    }
                    Some(start) => {
                        let body = &data[start..];
                        let end = total - 1;
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                    }
                    None => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&data).await;
                    }
                }
            });
        }
    });

    (url, handle)
}

#[tokio::test]
async fn resumable_download_supports_head_range_sha256_and_cancel() {
    let payload: Vec<u8> = (0..16_384u32).map(|i| (i % 251) as u8).collect();
    let payload_arc = Arc::new(payload.clone());
    let (base_url, server) = spawn_mock_range_server(payload_arc).await;

    let tmp = TempDir::new("download");
    let opts = DownloadOptions {
        base_url: base_url.clone(),
        expected_sha256: None,
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
    };
    let client = build_client(&opts).unwrap();

    // HEAD size query.
    let artifact = exact_artifact(&ModelId::Tiny, ModelQuantization::Q5_1).unwrap();
    let remote_size = fetch_remote_size_url(&client, &artifact.download_url(&base_url).unwrap())
        .await
        .unwrap();
    assert_eq!(remote_size, payload.len() as u64);

    // Pre-populate `.part` to verify HTTP Range resumption.
    let split = 5_000usize;
    let part_path = artifact.part_path(tmp.path()).unwrap();
    let final_path = artifact.local_path(tmp.path()).unwrap();
    fs::write(&part_path, &payload[..split]).unwrap();

    let mut progress_points = Vec::new();
    let cancel = AtomicBool::new(false);
    let out_path = download_artifact(&client, &artifact, tmp.path(), &opts, &cancel, |p| {
        progress_points.push(p)
    })
    .await
    .unwrap();

    assert_eq!(out_path, final_path);
    assert!(!part_path.exists());
    assert_eq!(fs::read(&final_path).unwrap(), payload);
    assert_eq!(progress_points.first().unwrap().resumed_from, split as u64);
    assert_eq!(progress_points.last().unwrap().percent, 100.0);
    let expected_sha = compute_sha256(&final_path).unwrap();

    // Verify SHA-256 mismatch rejects and removes partial file.
    let bad_final = tmp.path().join("bad.bin");
    let bad_part = tmp.path().join("bad.bin.part");
    let err = download_url_to_path(
        &client,
        &format!("{base_url}/bad.bin"),
        &bad_final,
        &bad_part,
        Some("0000000000000000000000000000000000000000000000000000000000000000"),
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, WhisperEngineError::ChecksumMismatch { .. }));
    assert!(!bad_final.exists());
    assert!(!bad_part.exists());

    // Verify matching SHA-256 succeeds cleanly.
    let ok_final = tmp.path().join("verified.bin");
    let ok_part = tmp.path().join("verified.bin.part");
    download_url_to_path(
        &client,
        &format!("{base_url}/verified.bin"),
        &ok_final,
        &ok_part,
        Some(&expected_sha),
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&ok_final).unwrap(), payload);

    // Pre-cancelled download returns Cancelled immediately without creating target.
    let cancel_final = tmp.path().join("cancel.bin");
    let cancel_part = tmp.path().join("cancel.bin.part");
    let err = download_url_to_path(
        &client,
        &format!("{base_url}/cancel.bin"),
        &cancel_final,
        &cancel_part,
        None,
        &AtomicBool::new(true),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, WhisperEngineError::Cancelled));
    assert!(!cancel_final.exists());

    // Missing remote file returns HttpStatus(404).
    let err = fetch_remote_size_url(&client, &format!("{base_url}/missing.bin"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        WhisperEngineError::HttpStatus { status: 404, .. }
    ));

    server.abort();
}

#[test]
fn vad_detects_speech_and_clamps_restored_timestamps() {
    let mut audio = Vec::with_capacity(SAMPLE_RATE * 4);
    // 1.0 s silence
    audio.extend(std::iter::repeat_n(0.0f32, SAMPLE_RATE));
    // 1.0 s 440 Hz tone (voiced speech proxy)
    for i in 0..SAMPLE_RATE {
        let t = i as f32 / SAMPLE_RATE as f32;
        audio.push(0.25 * (2.0 * std::f32::consts::PI * 440.0 * t).sin());
    }
    // 1.0 s silence
    audio.extend(std::iter::repeat_n(0.0f32, SAMPLE_RATE));
    // 1.0 s 300 Hz tone
    for i in 0..SAMPLE_RATE {
        let t = i as f32 / SAMPLE_RATE as f32;
        audio.push(0.20 * (2.0 * std::f32::consts::PI * 300.0 * t).sin());
    }

    let spans = detect_speech_spans(&audio, &VadConfig::default());
    assert_eq!(spans.len(), 2, "expected 2 speech spans, got {spans:?}");
    assert!(spans[0].start_secs() >= 0.8 && spans[0].start_secs() <= 1.05);
    assert!(spans[0].end_secs() >= 1.95 && spans[0].end_secs() <= 2.25);
    assert!(spans[1].start_secs() >= 2.8 && spans[1].start_secs() <= 3.05);
    assert!(spans[1].end_secs() <= 4.0);

    // Timestamp clamping invariant: always within [offset, offset + block_dur].
    assert_eq!(restore_timestamp(-5.0, 1.0, 30.0, 60.0), 61.0);
    assert_eq!(restore_timestamp(50.0, 1.0, 30.0, 60.0), 90.0);
    assert_eq!(restore_timestamp(2.5, 4.0, 30.0, 10.0), 16.5);
}

#[test]
fn progress_tracker_is_monotonic_and_caps_at_99_until_finish() {
    let mut tracker = ProgressTracker::new();
    let duration = 100.0;

    let p1 = tracker.update(25.0, duration);
    assert_eq!(p1.processed, 25.0);
    assert_eq!(p1.percent, Some(25.0));

    // Regressing position never moves processed or percent backwards.
    let p2 = tracker.update(10.0, duration);
    assert_eq!(p2.processed, 25.0);
    assert_eq!(p2.percent, Some(25.0));

    // Reaching duration still caps percent at 99% until explicit finish().
    let p3 = tracker.update(120.0, duration);
    assert_eq!(p3.processed, 100.0);
    assert_eq!(p3.percent, Some(99.0));
    assert_eq!(p3.eta, Some(0.0));

    let done = tracker.finish(duration);
    assert_eq!(done.processed, 100.0);
    assert_eq!(done.percent, Some(100.0));
    assert_eq!(done.eta, Some(0.0));
}

#[test]
fn devices_always_include_cpu_and_parse_targets() {
    let devices = list_devices();
    assert!(!devices.is_empty());
    let cpu = devices.iter().find(|d| d.id == "cpu").expect("CPU device");
    assert_eq!(cpu.kind, DeviceKind::Cpu);
    assert!(cpu.compute_types.contains(&"q8_0".to_string()));
    assert!(cpu.compute_types.contains(&"auto".to_string()));

    assert_eq!(DeviceTarget::parse("cpu").unwrap(), DeviceTarget::Cpu);
    assert_eq!(
        DeviceTarget::parse("vulkan:0").unwrap(),
        DeviceTarget::Vulkan(0)
    );
    assert!(DeviceTarget::parse("cuda:0").is_err());
    assert!(DeviceTarget::parse("vulkan:-1").is_err());
}

#[test]
fn engine_rejects_uninstalled_model_and_invalid_options() {
    let tmp = TempDir::new("engine-load");
    let mut engine = WhisperEngine::new();
    assert!(!engine.is_loaded());

    let opts = Options {
        model: ModelId::Tiny,
        device: "cpu".to_string(),
        compute_type: "q8_0".to_string(),
        quantization: Some(ModelQuantization::Q8_0),
        language: "pt".to_string(),
        threads: 1,
        vad: true,
    };

    let err = engine.load(&opts, tmp.path()).unwrap_err();
    assert!(matches!(err, WhisperEngineError::ModelNotInstalled { .. }));

    let mut bad_threads = opts.clone();
    bad_threads.threads = logical_cpu_count() + 1;
    let err = engine.load(&bad_threads, tmp.path()).unwrap_err();
    assert!(matches!(err, WhisperEngineError::InvalidThreads { .. }));

    let mut bad_device = opts.clone();
    bad_device.device = "invalid:0".to_string();
    let err = engine.load(&bad_device, tmp.path()).unwrap_err();
    assert!(matches!(err, WhisperEngineError::InvalidDevice(_)));

    let err = engine.verify_options(&opts).unwrap_err();
    assert!(matches!(err, WhisperEngineError::ModelNotLoaded));
}

#[test]
fn bundled_benchmark_wav_decodes_to_16k_mono() {
    let samples = decode_wav_to_16k_mono(BUNDLED_BENCHMARK_WAV).expect("decode benchmark.wav");
    let dur = samples.len() as f64 / SAMPLE_RATE as f64;
    assert!(dur > 9.5 && dur < 10.5, "unexpected duration {dur}s");
    assert!(
        samples
            .iter()
            .all(|s| s.is_finite() && *s >= -1.0 && *s <= 1.0)
    );
}

#[test]
fn tail_chars_handles_unicode_safely() {
    assert_eq!(tail_chars("olá mundo", 5), "mundo");
    assert_eq!(tail_chars("ação", 10), "ação");
    assert_eq!(tail_chars("abcdef", 0), "");
    assert_eq!(tail_chars("aéiou", 4), "éiou");
}
