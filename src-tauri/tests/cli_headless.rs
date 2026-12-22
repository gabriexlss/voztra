//! End-to-end headless CLI tests against the real built `voztra` binary.
//!
//! Runs with `DISPLAY` and `WAYLAND_DISPLAY` cleared to prove the CLI never
//! initializes GTK/WebView or requires a graphical session.

use std::path::Path;

use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::Command;
use voztra_audio::encode_wav_16khz_mono;
use voztra_protocol::{ApiProtocol, EngineProfile, EngineProvider, ModelId, Options, Segment};
use voztra_storage::{AppSettings, write_json_pretty_atomic};

fn voztra_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voztra")
}

fn headless_cmd() -> Command {
    let mut cmd = Command::new(voztra_bin());
    cmd.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    cmd
}

fn assert_no_gui_errors(stderr: &str) {
    let lower = stderr.to_ascii_lowercase();
    for forbidden in ["cannot open display", "gtk", "wayland", "webkit", "webview"] {
        assert!(
            !lower.contains(forbidden),
            "headless CLI must not initialize GUI (matched '{forbidden}' in stderr):\n{stderr}"
        );
    }
}

fn write_test_wav(path: &Path) {
    let samples = vec![0.0f32; 16_000];
    let bytes = encode_wav_16khz_mono(&samples);
    std::fs::write(path, bytes).expect("write test wav");
}

fn write_mock_engines_file(data_dir: &Path, base_url: &str) {
    let profile = EngineProfile {
        id: "mock-openai".to_string(),
        name: "Mock OpenAI".to_string(),
        provider: EngineProvider::Openai,
        base_url: base_url.to_string(),
        protocol: ApiProtocol::OpenaiTranscription,
        model: "gpt-4o-transcribe".to_string(),
        ..EngineProfile::default()
    };
    let payload = json!({
        "version": 2,
        "activeId": "whisper",
        "records": [
            {
                "profile": profile,
                "hasStoredKey": false
            }
        ]
    });
    write_json_pretty_atomic(data_dir.join("engines.json"), &payload).expect("write engines.json");
}

async fn spawn_mock_openai_server(
    transcript_text: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let mut content_len: Option<usize> = None;
        let mut header_end: Option<usize> = None;
        loop {
            let n = socket.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if header_end.is_none()
                && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let headers = String::from_utf8_lossy(&raw[..pos]);
                for line in headers.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse::<usize>().ok();
                    }
                }
            }
            if let (Some(he), Some(cl)) = (header_end, content_len)
                && raw.len() >= he + cl
            {
                break;
            }
        }
        let body = serde_json::to_vec(&json!({
            "text": transcript_text,
            "usage": { "type": "tokens", "input_tokens": 8, "output_tokens": 4, "total_tokens": 12 }
        }))
        .unwrap();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
        socket.write_all(&body).await.unwrap();
    });
    (format!("http://{addr}/v1"), handle)
}

#[tokio::test]
async fn top_level_and_transcribe_help_run_headlessly() {
    let top = headless_cmd().arg("--help").output().await.unwrap();
    let top_stdout = String::from_utf8_lossy(&top.stdout);
    let top_stderr = String::from_utf8_lossy(&top.stderr);
    assert!(top.status.success(), "stderr: {top_stderr}");
    assert_no_gui_errors(&top_stderr);
    assert!(top_stdout.contains("transcribe"), "stdout: {top_stdout}");
    assert!(top_stdout.contains("--worker"), "stdout: {top_stdout}");
    assert!(top_stdout.contains("--data-dir"), "stdout: {top_stdout}");

    let sub = headless_cmd()
        .args(["--data-dir", "/tmp/unused", "transcribe", "--help"])
        .output()
        .await
        .unwrap();
    let sub_stdout = String::from_utf8_lossy(&sub.stdout);
    let sub_stderr = String::from_utf8_lossy(&sub.stderr);
    assert!(sub.status.success(), "stderr: {sub_stderr}");
    assert_no_gui_errors(&sub_stderr);
    for flag in [
        "--format",
        "--output",
        "--model",
        "--quant",
        "--language",
        "--device",
        "--threads",
        "--engine",
        "--vad",
        "--no-vad",
        "--download",
        "--data-dir",
        "--quiet",
    ] {
        assert!(
            sub_stdout.contains(flag),
            "expected '{flag}' in transcribe help:\n{sub_stdout}"
        );
    }
}

#[tokio::test]
async fn transcribe_rejects_missing_file_and_invalid_format() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("does-not-exist.wav");

    let missing_out = headless_cmd()
        .args(["transcribe"])
        .arg(&missing)
        .args(["--data-dir"])
        .arg(tmp.path())
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&missing_out.stderr);
    let stdout = String::from_utf8_lossy(&missing_out.stdout);
    assert!(!missing_out.status.success());
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert!(stderr.contains("not found"), "stderr: {stderr}");
    assert_no_gui_errors(&stderr);

    let wav = tmp.path().join("sample.wav");
    write_test_wav(&wav);
    let bad_fmt = headless_cmd()
        .args(["transcribe"])
        .arg(&wav)
        .args(["--format", "invalidfmt", "--data-dir"])
        .arg(tmp.path())
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&bad_fmt.stderr);
    let stdout = String::from_utf8_lossy(&bad_fmt.stdout);
    assert!(!bad_fmt.status.success());
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert!(stderr.contains("invalid --format"), "stderr: {stderr}");
    assert_no_gui_errors(&stderr);
}

#[tokio::test]
async fn transcribe_refuses_silent_download_and_respects_settings_model() {
    let tmp = TempDir::new().unwrap();
    let wav = tmp.path().join("sample.wav");
    write_test_wav(&wav);

    let settings = AppSettings {
        default_options: Options {
            model: ModelId::Base,
            ..Options::default()
        },
        ..AppSettings::default()
    };
    write_json_pretty_atomic(tmp.path().join("settings.json"), &settings).unwrap();

    let output = headless_cmd()
        .args(["transcribe"])
        .arg(&wav)
        .args(["--data-dir"])
        .arg(tmp.path())
        .output()
        .await
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success());
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert!(
        stderr.contains("base"),
        "expected model 'base' from settings.json in stderr: {stderr}"
    );
    assert!(
        stderr.contains("--download"),
        "expected --download hint in stderr: {stderr}"
    );
    assert_no_gui_errors(&stderr);
    assert!(
        !tmp.path().join("models").exists(),
        "models directory must not be created or populated without --download"
    );
}

#[tokio::test]
async fn transcribe_rejects_unknown_remote_profile() {
    let tmp = TempDir::new().unwrap();
    let wav = tmp.path().join("sample.wav");
    write_test_wav(&wav);

    let output = headless_cmd()
        .args(["transcribe"])
        .arg(&wav)
        .args(["--engine", "missing-profile", "--data-dir"])
        .arg(tmp.path())
        .output()
        .await
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success());
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert!(stderr.contains("missing-profile"), "stderr: {stderr}");
    assert_no_gui_errors(&stderr);
}

#[tokio::test]
async fn transcribe_remote_profile_outputs_srt_to_stdout_and_json_to_file() {
    let tmp = TempDir::new().unwrap();
    let wav = tmp.path().join("sample.wav");
    write_test_wav(&wav);

    // 1. SRT to stdout with --quiet (stderr must be empty).
    let (base_url, server1) = spawn_mock_openai_server("Olá do modo CLI!").await;
    write_mock_engines_file(tmp.path(), &base_url);

    let srt_out = headless_cmd()
        .args(["--data-dir"])
        .arg(tmp.path())
        .args(["transcribe"])
        .arg(&wav)
        .args(["--engine", "mock-openai", "--format", "srt", "--quiet"])
        .output()
        .await
        .unwrap();
    let srt_stdout = String::from_utf8_lossy(&srt_out.stdout);
    let srt_stderr = String::from_utf8_lossy(&srt_out.stderr);
    assert!(srt_out.status.success(), "stderr: {srt_stderr}");
    assert!(
        srt_stderr.is_empty(),
        "expected empty stderr with --quiet, got: {srt_stderr}"
    );
    assert!(
        srt_stdout.contains("00:00:00,000 --> 00:00:01,000"),
        "stdout: {srt_stdout}"
    );
    assert!(
        srt_stdout.contains("Olá do modo CLI!"),
        "stdout: {srt_stdout}"
    );
    server1.abort();

    // 2. JSON to --output file (stdout must be empty, progress goes to stderr).
    let (base_url2, server2) = spawn_mock_openai_server("Saída em JSON").await;
    write_mock_engines_file(tmp.path(), &base_url2);
    let out_file = tmp.path().join("nested").join("transcript.json");

    let json_out = headless_cmd()
        .args(["transcribe"])
        .arg(&wav)
        .args(["--engine", "mock-openai", "--format", "json", "-o"])
        .arg(&out_file)
        .args(["--data-dir"])
        .arg(tmp.path())
        .output()
        .await
        .unwrap();
    let json_stdout = String::from_utf8_lossy(&json_out.stdout);
    let json_stderr = String::from_utf8_lossy(&json_out.stderr);
    assert!(json_out.status.success(), "stderr: {json_stderr}");
    assert!(
        json_stdout.is_empty(),
        "expected empty stdout when -o is used, got: {json_stdout}"
    );
    assert_no_gui_errors(&json_stderr);
    assert!(
        json_stderr.contains("Saved json transcript"),
        "stderr: {json_stderr}"
    );

    let raw_json = std::fs::read_to_string(&out_file).expect("read output json");
    let segments: Vec<Segment> = serde_json::from_str(&raw_json).expect("parse output json");
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].text, "Saída em JSON");
    server2.abort();
}
