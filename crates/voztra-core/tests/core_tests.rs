//! Integration & unit tests for `voztra-core` (queue, generation staleness, updater,
//! engine guards, peak tracking, exports, confirmations, and mock worker supervision).

use std::fs;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use voztra_core::{
    CoreError, NativeUpdater, PeakTracker, UpdateConfig, UpdateManifest, is_event_current,
    sha256_hex,
};
use voztra_protocol::{ModelId, ModelQuantization, Options, UpdateMode, UpdateStatus};

#[test]
fn updater_parses_release_yml_linux_and_windows_manifests() {
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);

    // Exact shape emitted by `.github/workflows/release.yml` for Linux (no `name` field).
    let linux_json = json!({
        "version": "2.1.0",
        "tag": "v2.1.0",
        "published_at": "2026-12-20T00:00:00Z",
        "notes": "## Release 2.1.0\n\n- Improved Vulkan support",
        "assets": {
            "appimage": {
                "url": "https://github.com/gabriexlss/voztra/releases/download/v2.1.0/Voztra-2.1.0-x86_64.AppImage?download=1#frag",
                "sha256": sha_a,
                "size": 123456
            },
            "deb": {
                "url": "https://github.com/gabriexlss/voztra/releases/download/v2.1.0/voztra_2.1.0_amd64.deb",
                "sha256": sha_b,
                "size": 654321
            }
        }
    });
    let linux: UpdateManifest = serde_json::from_value(linux_json).unwrap();
    assert_eq!(linux.version, "2.1.0");
    assert_eq!(linux.assets.len(), 2);
    assert!(
        linux
            .assets
            .iter()
            .any(|a| a.name == "Voztra-2.1.0-x86_64.AppImage" && a.size == Some(123456))
    );
    assert!(
        linux
            .assets
            .iter()
            .any(|a| a.name == "voztra_2.1.0_amd64.deb" && a.size == Some(654321))
    );

    // Exact shape emitted by `.github/workflows/release.yml` for Windows (no `name` field).
    let windows_json = json!({
        "version": "2.1.0",
        "tag": "v2.1.0",
        "published_at": "2026-12-20T00:00:00Z",
        "notes": "## Release 2.1.0",
        "assets": {
            "installer": {
                "url": "https://github.com/gabriexlss/voztra/releases/download/v2.1.0/Voztra-2.1.0-setup.exe",
                "sha256": sha_a,
                "size": 222222
            },
            "portable": {
                "url": "https://github.com/gabriexlss/voztra/releases/download/v2.1.0/Voztra-2.1.0-portable.zip",
                "sha256": sha_b,
                "size": 333333
            }
        }
    });
    let windows: UpdateManifest = serde_json::from_value(windows_json).unwrap();
    assert_eq!(windows.assets.len(), 2);
    assert!(
        windows
            .assets
            .iter()
            .any(|a| a.name == "Voztra-2.1.0-setup.exe" && a.size == Some(222222))
    );
    assert!(
        windows
            .assets
            .iter()
            .any(|a| a.name == "Voztra-2.1.0-portable.zip" && a.size == Some(333333))
    );
}

#[test]
fn generation_staleness_filter() {
    assert!(is_event_current(3, 3, Some(3)));
    assert!(is_event_current(3, 3, None));
    assert!(!is_event_current(3, 2, Some(2)));
    assert!(!is_event_current(3, 2, None));
    assert!(!is_event_current(3, 3, Some(2)));
    assert!(!is_event_current(3, 3, Some(4)));
}

#[test]
fn peak_tracker_records_highest_and_flushes() {
    let mut tracker = PeakTracker::default();
    let opts = Options::default();
    assert!(
        tracker
            .take_observation("2026-12-19T00:00:00Z".into())
            .is_none()
    );

    tracker.record_sample(999);
    assert!(
        tracker
            .take_observation("2026-12-19T00:00:00Z".into())
            .is_none()
    );

    tracker.start(opts.clone());
    tracker.record_sample(500);
    tracker.record_sample(1200);
    tracker.record_sample(800);

    let obs = tracker
        .take_observation("2026-12-19T00:01:00Z".into())
        .expect("should emit dirty observation");
    assert_eq!(obs.model, opts.model);
    assert_eq!(obs.peak_ram, 1200);
    assert_eq!(obs.last_ram, 800);
    assert!(
        tracker
            .take_observation("2026-12-19T00:02:00Z".into())
            .is_none()
    );

    tracker.record_sample(1500);
    let stopped = tracker.stop("2026-12-19T00:03:00Z".into()).unwrap();
    assert_eq!(stopped.peak_ram, 1500);
    assert!(tracker.stop("2026-12-19T00:04:00Z".into()).is_none());
}

#[tokio::test]
async fn updater_checks_semver_and_verifies_sha256() {
    let payload = b"voztra-update-binary-payload-v2.1.0".to_vec();
    let good_sha = sha256_hex(&payload);
    let bad_sha = "0".repeat(64);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{addr}");

    let manifest_good = serde_json::to_vec(&json!({
        "version": "v2.1.0",
        "tag": "v2.1.0",
        "published_at": "2026-12-20T00:00:00Z",
        "notes": "Bug fixes and speedups",
        "assets": [
            {
                "name": "voztra-linux-x86_64.AppImage",
                "url": format!("{server_url}/asset.bin"),
                "sha256": good_sha,
                "size": payload.len()
            }
        ]
    }))
    .unwrap();

    let manifest_bad = serde_json::to_vec(&json!({
        "version": "2.2.0",
        "assets": {
            "linux-x86_64": {
                "name": "voztra-linux-x86_64.AppImage",
                "url": format!("{server_url}/asset.bin"),
                "sha256": bad_sha
            }
        }
    }))
    .unwrap();

    let manifest_current = serde_json::to_vec(&json!({
        "version": "2.0.0",
        "assets": []
    }))
    .unwrap();

    let routes = vec![
        ("/good.json".to_string(), "application/json", manifest_good),
        ("/bad.json".to_string(), "application/json", manifest_bad),
        (
            "/current.json".to_string(),
            "application/json",
            manifest_current,
        ),
        (
            "/asset.bin".to_string(),
            "application/octet-stream",
            payload.clone(),
        ),
    ];

    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some((_, content_type, body)) = routes.iter().find(|(p, _, _)| p == path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                } else {
                    let _ = socket
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        }
    });

    let tmp = TempDir::new().unwrap();

    // 1. Same version -> Current
    let mut updater = NativeUpdater::new(UpdateConfig {
        manifest_url: format!("{server_url}/current.json"),
        current_version: "2.0.0".into(),
        download_dir: tmp.path().join("dl1"),
        mode: UpdateMode::Installed,
        data_path: tmp.path().to_string_lossy().into_owned(),
        automatic: true,
        platform_hint: "linux".into(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
    })
    .unwrap();
    let st = updater.check().await.unwrap();
    assert_eq!(st.status, UpdateStatus::Current);
    assert!(st.available_version.is_none());

    // 2. Newer version + valid SHA-256 -> Downloaded & verified
    let mut updater = NativeUpdater::new(UpdateConfig {
        manifest_url: format!("{server_url}/good.json"),
        current_version: "2.0.0".into(),
        download_dir: tmp.path().join("dl2"),
        mode: UpdateMode::Installed,
        data_path: tmp.path().to_string_lossy().into_owned(),
        automatic: true,
        platform_hint: "linux".into(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
    })
    .unwrap();
    let st = updater.check().await.unwrap();
    assert_eq!(st.status, UpdateStatus::Available);
    assert_eq!(st.available_version.as_deref(), Some("2.1.0"));
    let mut saw_progress = false;
    let file_path = updater
        .download(|pct| {
            if pct >= 100.0 {
                saw_progress = true;
            }
        })
        .await
        .unwrap();
    assert!(saw_progress);
    assert_eq!(fs::read(&file_path).unwrap(), payload);
    assert_eq!(updater.state().status, UpdateStatus::Downloaded);
    let install_path = updater.install().unwrap();
    assert_eq!(install_path, file_path);
    assert_eq!(updater.state().status, UpdateStatus::Installing);

    // 3. Bad SHA-256 (also tests map-shaped assets!) -> ChecksumMismatch & removes .part
    let mut updater = NativeUpdater::new(UpdateConfig {
        manifest_url: format!("{server_url}/bad.json"),
        current_version: "2.0.0".into(),
        download_dir: tmp.path().join("dl3"),
        mode: UpdateMode::Installed,
        data_path: tmp.path().to_string_lossy().into_owned(),
        automatic: true,
        platform_hint: "linux".into(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
    })
    .unwrap();
    assert_eq!(
        updater.check().await.unwrap().status,
        UpdateStatus::Available
    );
    let err = updater.download(|_| {}).await.unwrap_err();
    assert!(matches!(err, CoreError::ChecksumMismatch { .. }));
    assert_eq!(updater.state().status, UpdateStatus::Error);
    assert!(
        !tmp.path()
            .join("dl3/voztra-linux-x86_64.AppImage.part")
            .exists()
    );

    server_task.abort();
}

#[cfg(unix)]
mod unix_orchestrator_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use voztra_core::{BackendEvent, CoreConfig, RenameKind, VoztraCore};
    use voztra_protocol::{
        ApiProtocol, EngineProfile, EngineProvider, JobStatus, ModelState, Segment,
    };
    use voztra_storage::{ExportFormat, MemorySecretBackend};

    fn write_mock_worker(dir: &TempDir, script_body: &str) -> PathBuf {
        let path = dir.path().join("mock-worker.py");
        let full = format!("#!/usr/bin/env python3\n{script_body}\n");
        fs::write(&path, full).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn default_test_config(data_dir: PathBuf, worker_exe: PathBuf) -> CoreConfig {
        CoreConfig {
            data_dir: Some(data_dir),
            worker_executable: Some(worker_exe),
            use_instance_lock: false,
            start_worker_on_boot: true,
            enable_telemetry_loop: false,
            telemetry_interval: Duration::from_secs(1),
            startup_timeout: Duration::from_secs(10),
            cancel_timeout: Duration::from_secs(1),
            updater_manifest_url: None,
        }
    }

    const MOCK_WORKER_SCRIPT: &str = r#"
import json, sys, time, threading

mode = "whisper"
for i, a in enumerate(sys.argv):
    if a == "--worker" and i + 1 < len(sys.argv):
        mode = sys.argv[i + 1]

lock = threading.Lock()
def emit(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

emit({
    "type": "ready",
    "devices": [{"id": "cpu", "name": "Mock CPU", "computeTypes": ["q8_0"], "kind": "cpu"}],
    "threads": 4,
    "cpuName": "Mock CPU",
    "totalRam": 8589934592,
    "models": []
})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    cmd = json.loads(line)
    t = cmd.get("type")
    rid = cmd.get("requestId")
    gen = cmd.get("generation")

    if t == "catalog":
        emit({"type": "response", "requestId": rid, "generation": gen, "ok": True, "result": []})
    elif t == "load":
        emit({"type": "response", "requestId": rid, "generation": gen, "ok": True, "result": cmd.get("options")})
    elif t == "start":
        jid = cmd.get("jobId")
        path = cmd.get("audioPath") or ""
        if path.endswith("hang.wav"):
            # Intentionally ignore cancel to trigger 2s forced kill fallback
            pass
        elif path.endswith("crash.wav"):
            emit({"type": "error", "generation": gen, "message": "Fatal simulated crash"})
        else:
            emit({"type": "segment", "generation": gen, "jobId": jid, "segment": {"start": 0.0, "end": 1.0, "text": f"Transcribed {jid}"}})
            emit({"type": "complete", "generation": gen, "jobId": jid, "segments": [{"start": 0.0, "end": 1.0, "text": f"Transcribed {jid}"}], "elapsed": 0.05, "duration": 1.0})
    elif t == "cancel":
        # Ignore cooperative cancel for hang.wav test
        pass
"#;

    #[tokio::test]
    async fn orchestrator_batch_validation_queue_cancel_export_and_switching() {
        let tmp = TempDir::new().unwrap();
        let mock_exe = write_mock_worker(&tmp, MOCK_WORKER_SCRIPT);
        let data_dir = tmp.path().join("data");

        let file1 = tmp.path().join("a.wav");
        let file2 = tmp.path().join("b.wav");
        let hang = tmp.path().join("hang.wav");
        let crash = tmp.path().join("crash.wav");
        fs::write(&file1, b"RIFF0000WAVE").unwrap();
        fs::write(&file2, b"RIFF0000WAVE").unwrap();
        fs::write(&hang, b"RIFF0000WAVE").unwrap();
        fs::write(&crash, b"RIFF0000WAVE").unwrap();

        let core = VoztraCore::boot_with_secrets(
            default_test_config(data_dir.clone(), mock_exe),
            Box::new(MemorySecretBackend::new(true)),
        )
        .await
        .unwrap();

        let mut rx = core.subscribe();
        let snap = core.snapshot().await;
        assert!(snap.ready);
        assert_eq!(snap.model_state, ModelState::Unloaded);

        // 1. Batch validation rejects unloaded model WITHOUT writing to SQLite.
        let imported = core
            .import_paths(vec![file1.clone(), file2.clone()])
            .await
            .unwrap();
        let opts = Options {
            model: ModelId::Small,
            device: "cpu".into(),
            compute_type: "q8_0".into(),
            quantization: Some(ModelQuantization::Q8_0),
            language: "auto".into(),
            threads: 4,
            vad: true,
        };
        let err = core
            .start_request(imported.clone(), opts.clone())
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::ModelNotLoaded));
        assert!(core.snapshot().await.jobs.is_empty());

        // 2. Manual load succeeds.
        core.load_model(opts.clone()).await.unwrap();
        assert_eq!(core.snapshot().await.model_state, ModelState::Loaded);

        // 3. Batch validation rejects missing file WITHOUT writing partial batch.
        let missing_err = core
            .start_request(
                vec![
                    imported[0].clone(),
                    voztra_protocol::AudioFile {
                        id: "missing".into(),
                        name: "missing.wav".into(),
                        path: tmp
                            .path()
                            .join("does-not-exist.wav")
                            .to_string_lossy()
                            .into_owned(),
                    },
                ],
                opts.clone(),
            )
            .await
            .unwrap_err();
        assert!(matches!(missing_err, CoreError::Validation(_)));
        assert!(core.snapshot().await.jobs.is_empty());

        // 4. Start 2-file request; both complete sequentially via pump_queue.
        let req = core.start_request(imported, opts.clone()).await.unwrap();
        assert_eq!(req.job_ids.len(), 2);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let s = core.snapshot().await;
            if s.jobs.len() == 2 && s.jobs.iter().all(|j| j.status == JobStatus::Complete) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "jobs did not complete in time"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // Rename & FTS5 search.
        core.rename(RenameKind::Job, &req.job_ids[0], "Reunião importante")
            .await
            .unwrap();
        let hits = core.search_history("reuniao").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].job_id, req.job_ids[0]);

        // Export completed job WITH override updates job.segments.
        let export_path = tmp.path().join("out.txt");
        let edited = vec![Segment {
            timing: None,
            start: 0.0,
            end: 2.0,
            text: "Edited text".into(),
            words: vec![],
        }];
        core.export_job(
            &req.job_ids[0],
            ExportFormat::Txt,
            Some(edited.clone()),
            &export_path,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&export_path).unwrap(), "Edited text");
        let updated_job = core
            .snapshot()
            .await
            .jobs
            .into_iter()
            .find(|j| j.id == req.job_ids[0])
            .unwrap();
        assert_eq!(updated_job.segments, edited);

        // Export completed job as Markdown, CSV, and DOCX with metadata.
        let md_path = tmp.path().join("out.md");
        core.export_job(&req.job_ids[0], ExportFormat::Md, None, &md_path)
            .unwrap();
        let md = fs::read_to_string(&md_path).unwrap();
        assert!(md.starts_with("# Reunião importante\n"));
        assert!(md.contains("Edited text"));

        let csv_path = tmp.path().join("out.csv");
        core.export_job(&req.job_ids[0], ExportFormat::Csv, None, &csv_path)
            .unwrap();
        let csv = fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains("index,start_sec,end_sec,start_time,end_time,text"));
        assert!(csv.contains("Edited text"));

        let docx_path = tmp.path().join("out.docx");
        core.export_job(&req.job_ids[0], ExportFormat::Docx, None, &docx_path)
            .unwrap();
        let docx_bytes = fs::read(&docx_path).unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        // 5. Hanging job: test engine-switch guard while busy + export does NOT overwrite running job + forced cancel kills/restarts!
        let hang_files = core.import_paths(vec![hang, file1.clone()]).await.unwrap();
        let hang_req = core.start_request(hang_files, opts.clone()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        let busy_err = core.switch_engine("whisper").await.unwrap_err();
        assert!(matches!(busy_err, CoreError::Busy(_)));

        // Export while job is Running must NOT overwrite job.segments.
        let running_export = tmp.path().join("running.txt");
        core.export_job(
            &hang_req.job_ids[0],
            ExportFormat::Txt,
            Some(vec![Segment {
                timing: None,
                start: 0.0,
                end: 1.0,
                text: "Should not persist".into(),
                words: vec![],
            }]),
            &running_export,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&running_export).unwrap(),
            "Should not persist"
        );
        let running_job = core
            .snapshot()
            .await
            .jobs
            .into_iter()
            .find(|j| j.id == hang_req.job_ids[0])
            .unwrap();
        assert_eq!(running_job.status, JobStatus::Running);
        assert!(running_job.segments.is_empty());

        // Cancel triggers forced kill & respawn after 1s test timeout; queued second job is Cancelled.
        core.cancel().await.unwrap();
        let after_cancel = core.snapshot().await;
        assert!(after_cancel.ready);
        assert_eq!(after_cancel.model_state, ModelState::Unloaded);
        let j0 = after_cancel
            .jobs
            .iter()
            .find(|j| j.id == hang_req.job_ids[0])
            .unwrap();
        let j1 = after_cancel
            .jobs
            .iter()
            .find(|j| j.id == hang_req.job_ids[1])
            .unwrap();
        assert_eq!(j0.status, JobStatus::Cancelled);
        assert_eq!(j1.status, JobStatus::Cancelled);

        // 6. Fatal worker error marks active + queued jobs Interrupted.
        core.load_model(opts.clone()).await.unwrap();
        let crash_files = core.import_paths(vec![crash, file2]).await.unwrap();
        let crash_req = core.start_request(crash_files, opts.clone()).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let s = core.snapshot().await;
            let cj0 = s
                .jobs
                .iter()
                .find(|j| j.id == crash_req.job_ids[0])
                .unwrap();
            let cj1 = s
                .jobs
                .iter()
                .find(|j| j.id == crash_req.job_ids[1])
                .unwrap();
            if cj0.status == JobStatus::Interrupted && cj1.status == JobStatus::Interrupted {
                assert!(!s.ready);
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fatal crash did not interrupt jobs"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // 7. Save remote profile & temporary draft; switching discards draft of previous engine.
        let saved_profile = core
            .save_engine(
                EngineProfile {
                    name: "OpenAI Test".into(),
                    provider: EngineProvider::Openai,
                    base_url: "https://api.openai.com/v1".into(),
                    protocol: ApiProtocol::OpenaiTranscription,
                    model: "whisper-1".into(),
                    ..EngineProfile::default()
                },
                Some("sk-test-secret"),
                true,
            )
            .await
            .unwrap();

        let draft_profile = core
            .apply_engine(
                EngineProfile {
                    name: "Draft Only".into(),
                    provider: EngineProvider::Openai,
                    base_url: "https://api.openai.com/v1".into(),
                    protocol: ApiProtocol::OpenaiTranscription,
                    model: "whisper-1".into(),
                    ..EngineProfile::default()
                },
                Some("sk-draft"),
            )
            .await
            .unwrap();

        let after_switch = core.switch_engine(&draft_profile.id).await.unwrap();
        assert_eq!(
            after_switch.engines.as_ref().unwrap().active_id,
            draft_profile.id
        );
        assert!(after_switch.ready);

        // Switching back to saved profile discards the temporary draft!
        let after_switch_back = core.switch_engine(&saved_profile.id).await.unwrap();
        let engine_state = after_switch_back.engines.unwrap();
        assert_eq!(engine_state.active_id, saved_profile.id);
        assert!(
            engine_state
                .profiles
                .iter()
                .all(|p| p.id != draft_profile.id)
        );

        // 8. Confirmation request/answer roundtrip.
        let confirm_core = core.clone();
        let ask_task = tokio::spawn(async move {
            confirm_core
                .request_confirmation("Confirm?".into(), "Switch engine".into(), "switch".into())
                .await
                .unwrap()
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(BackendEvent::Confirmation(req)) =
                tokio::time::timeout_at(deadline, rx.recv()).await.unwrap()
            {
                assert!(core.answer_confirmation(&req.id, true).await);
                break;
            }
        }
        assert!(ask_task.await.unwrap());

        core.shutdown().await;
    }

    const SLOW_RPC_WORKER_SCRIPT: &str = r#"
import json, sys, time, threading

lock = threading.Lock()
cancel_event = threading.Event()
def emit(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

emit({
    "type": "ready",
    "devices": [{"id": "cpu", "name": "Mock CPU", "computeTypes": ["q8_0"], "kind": "cpu"}],
    "threads": 4,
    "cpuName": "Mock CPU",
    "totalRam": 8589934592,
    "models": []
})

def handle_load(rid, gen, opts):
    emit({"type": "stage", "generation": gen, "message": "Loading model weights..."})
    emit({"type": "metrics", "generation": gen, "cpu": 25.0, "appCpu": 12.5, "ram": 1000, "totalRam": 8000, "appRam": 500, "coreRam": 450, "gpus": []})
    time.sleep(0.5)
    emit({"type": "response", "requestId": rid, "generation": gen, "ok": True, "result": opts})

def handle_download(rid, gen, model, quant):
    cancel_event.clear()
    emit({"type": "download", "requestId": rid, "generation": gen, "model": model, "quantization": quant, "percent": 33.5, "message": "Downloading..."})
    cancelled = cancel_event.wait(timeout=0.5)
    if cancelled:
        emit({"type": "response", "requestId": rid, "generation": gen, "ok": False, "message": "cancelled"})
    else:
        emit({"type": "download", "requestId": rid, "generation": gen, "model": model, "quantization": quant, "percent": 100.0, "message": "Done"})
        emit({"type": "response", "requestId": rid, "generation": gen, "ok": True, "result": {"ok": True}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    cmd = json.loads(line)
    t = cmd.get("type")
    rid = cmd.get("requestId")
    gen = cmd.get("generation")

    if t == "load":
        threading.Thread(target=handle_load, args=(rid, gen, cmd.get("options")), daemon=True).start()
    elif t == "download":
        threading.Thread(target=handle_download, args=(rid, gen, cmd.get("model"), cmd.get("quantization")), daemon=True).start()
    elif t == "catalog":
        emit({"type": "response", "requestId": rid, "generation": gen, "ok": True, "result": []})
    elif t == "cancel":
        cancel_event.set()
"#;

    #[tokio::test]
    async fn snapshot_returns_immediately_and_events_forward_during_slow_rpcs() {
        let tmp = TempDir::new().unwrap();
        let mock_exe = write_mock_worker(&tmp, SLOW_RPC_WORKER_SCRIPT);
        let data_dir = tmp.path().join("data");

        let core = VoztraCore::boot_with_secrets(
            default_test_config(data_dir, mock_exe),
            Box::new(MemorySecretBackend::new(true)),
        )
        .await
        .unwrap();

        let mut rx = core.subscribe();
        let opts = Options {
            model: ModelId::Small,
            device: "cpu".into(),
            compute_type: "q8_0".into(),
            quantization: Some(ModelQuantization::Q8_0),
            language: "auto".into(),
            threads: 4,
            vad: true,
        };

        // 1. Slow `load_model` (500ms) must NOT block `snapshot()`.
        let load_core = core.clone();
        let load_opts = opts.clone();
        let load_task = tokio::spawn(async move { load_core.load_model(load_opts).await });
        tokio::time::sleep(Duration::from_millis(60)).await;

        let t0 = std::time::Instant::now();
        let snap = core.snapshot().await;
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "snapshot() blocked during slow load_model: {elapsed:?}"
        );
        assert_eq!(snap.operation.as_deref(), Some("load"));
        assert_eq!(snap.model_state, ModelState::Loading);

        assert!(load_task.await.unwrap().is_ok());
        assert_eq!(core.snapshot().await.model_state, ModelState::Loaded);

        // 2. Slow `download_model` (500ms) must NOT block `snapshot()` or cooperative `cancel()`.
        let dl_core = core.clone();
        let dl_task = tokio::spawn(async move {
            dl_core
                .download_model(ModelId::Base, Some(ModelQuantization::Q5_0))
                .await
        });
        tokio::time::sleep(Duration::from_millis(60)).await;

        let t0 = std::time::Instant::now();
        let dl_snap = core.snapshot().await;
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "snapshot() blocked during slow download_model: {elapsed:?}"
        );
        assert_eq!(dl_snap.operation.as_deref(), Some("download"));

        // Cooperative cancel interrupts the download immediately without waiting 500ms.
        let t_cancel = std::time::Instant::now();
        core.cancel().await.unwrap();
        let dl_res = dl_task.await.unwrap();
        assert!(dl_res.is_err());
        assert!(
            t_cancel.elapsed() < Duration::from_millis(300),
            "cancel() was blocked by in-flight download RPC"
        );
        assert!(core.snapshot().await.operation.is_none());

        // 3. Verify Stage, Metrics, and Download events were all forwarded through BackendEvent.
        let mut saw_stage = false;
        let mut saw_metrics = false;
        let mut saw_download = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                BackendEvent::Stage { message, .. } if message.contains("Loading model") => {
                    saw_stage = true;
                }
                BackendEvent::Metrics(m) if m.core_ram == 450 => {
                    saw_metrics = true;
                }
                BackendEvent::Download {
                    model,
                    quantization,
                    percent,
                    ..
                } if model == ModelId::Base
                    && quantization == Some(ModelQuantization::Q5_0)
                    && (percent - 33.5).abs() < 0.01 =>
                {
                    saw_download = true;
                }
                _ => {}
            }
        }
        assert!(saw_stage, "expected WorkerEvent::Stage to be forwarded");
        assert!(saw_metrics, "expected WorkerEvent::Metrics to be forwarded");
        assert!(
            saw_download,
            "expected WorkerEvent::Download to be forwarded"
        );

        core.shutdown().await;
    }

    #[tokio::test]
    async fn save_engine_preserving_keeps_keyring_secret_when_key_and_remember_omitted() {
        use std::sync::Arc;
        use voztra_storage::{Result as StorageResult, SecretBackend};

        struct SharedMemorySecrets(Arc<MemorySecretBackend>);
        impl SecretBackend for SharedMemorySecrets {
            fn is_secure(&self) -> bool {
                self.0.is_secure()
            }
            fn get_secret(&self, profile_id: &str) -> StorageResult<Option<String>> {
                self.0.get_secret(profile_id)
            }
            fn set_secret(&self, profile_id: &str, secret: &str) -> StorageResult<()> {
                self.0.set_secret(profile_id, secret)
            }
            fn delete_secret(&self, profile_id: &str) -> StorageResult<()> {
                self.0.delete_secret(profile_id)
            }
        }

        let tmp = TempDir::new().unwrap();
        let mock_exe = write_mock_worker(&tmp, MOCK_WORKER_SCRIPT);
        let data_dir = tmp.path().join("data");
        let secrets = Arc::new(MemorySecretBackend::new(true));

        let mut cfg = default_test_config(data_dir, mock_exe);
        cfg.start_worker_on_boot = false;

        let core =
            VoztraCore::boot_with_secrets(cfg, Box::new(SharedMemorySecrets(Arc::clone(&secrets))))
                .await
                .unwrap();

        let saved = core
            .save_engine_preserving(
                EngineProfile {
                    name: "Initial Name".into(),
                    provider: EngineProvider::Openai,
                    base_url: "https://api.openai.com/v1".into(),
                    protocol: ApiProtocol::OpenaiTranscription,
                    model: "whisper-1".into(),
                    ..EngineProfile::default()
                },
                Some("sk-keep-me"),
                Some(true),
            )
            .await
            .unwrap();
        assert_eq!(saved.has_key, Some(true));
        assert!(secrets.contains(&saved.id));

        // Update profile metadata with key=None and remember=None -> MUST preserve keyring secret!
        let mut renamed = saved.clone();
        renamed.name = "Renamed Profile".into();
        let updated = core
            .save_engine_preserving(renamed.clone(), None, None)
            .await
            .unwrap();
        assert_eq!(updated.name, "Renamed Profile");
        assert_eq!(updated.has_key, Some(true));
        assert!(
            secrets.contains(&saved.id),
            "stored keyring secret must NOT be deleted when key=None and remember=None"
        );

        // Update with key=None and remember=Some(true) -> MUST preserve keyring secret!
        let mut updated2 = updated.clone();
        updated2.name = "Renamed Again".into();
        let updated2 = core
            .save_engine_preserving(updated2, None, Some(true))
            .await
            .unwrap();
        assert_eq!(updated2.has_key, Some(true));
        assert!(secrets.contains(&saved.id));

        // Explicit remember=Some(false) removes keyring secret while retaining session key.
        let unremembered = core
            .save_engine_preserving(updated2, None, Some(false))
            .await
            .unwrap();
        assert_eq!(unremembered.has_key, Some(true));
        assert!(!secrets.contains(&saved.id));

        // i18n payload + set_locale + update_settings_fields roundtrip.
        let (locale, locales, strings, _dir) = core.i18n_payload_data();
        assert!(!locale.is_empty());
        assert!(locales.len() >= 2);
        assert!(!strings.is_empty());
        let (next_locale, _, _, _) = core.set_locale("en-US").await.unwrap();
        assert_eq!(next_locale, "en-US");
        let settings = core
            .update_settings_fields(Some("dark".into()), None)
            .await
            .unwrap();
        assert_eq!(settings.theme, voztra_storage::ThemePreference::Dark);
        assert_eq!(settings.locale, "en-US");

        // Automatic updates toggle persists.
        let upd = core.set_automatic_updates(false).await.unwrap();
        assert!(!upd.automatic);
        assert!(!core.get_settings().auto_updates);
        assert!(!core.update_state().await.automatic);

        core.shutdown().await;
    }
}
