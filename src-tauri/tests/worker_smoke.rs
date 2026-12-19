//! End-to-end subprocess smoke tests against the real built `voztra` binary.

use std::process::Stdio;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;
use voztra_protocol::{
    ApiProtocol, EngineProfile, EngineProvider, ModelId, Options, WorkerCommand, WorkerEvent,
};

fn voztra_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voztra")
}

#[tokio::test]
async fn version_flag_prints_2_0_0() {
    let output = Command::new(voztra_bin())
        .arg("--version")
        .output()
        .await
        .expect("run voztra --version");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("2.0.0"),
        "expected version 2.0.0 in stdout, got: {stdout}"
    );
}

#[tokio::test]
async fn whisper_worker_ready_catalog_and_rejects_uninstalled_load() {
    let tmp = TempDir::new().unwrap();
    let mut child = Command::new(voztra_bin())
        .args(["--worker", "whisper", "--data-dir"])
        .arg(tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn whisper worker");

    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = child.stderr.take().unwrap();

    // 1. Expect ready event.
    let ready_line = match tokio::time::timeout(Duration::from_secs(15), lines.next_line())
        .await
        .expect("timeout waiting for ready")
        .expect("read ready")
    {
        Some(line) => line,
        None => {
            let mut err_buf = String::new();
            let _ = stderr.read_to_string(&mut err_buf).await;
            let status = child.wait().await.ok();
            panic!("whisper worker exited before emitting ready (status={status:?}):\n{err_buf}");
        }
    };
    let ready: WorkerEvent = serde_json::from_str(&ready_line).expect("parse ready event");
    assert!(
        matches!(ready, WorkerEvent::Ready { .. }),
        "got: {ready_line}"
    );

    // 2. Exact ci.yml smoke handshake: {"type":"catalog","requestId":"ci-smoke"}.
    stdin
        .write_all(b"{\"type\":\"catalog\",\"requestId\":\"ci-smoke\"}\n")
        .await
        .unwrap();
    stdin.flush().await.unwrap();

    let catalog_line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("timeout waiting for catalog")
        .expect("read catalog")
        .expect("catalog line");
    let catalog_ev: WorkerEvent = serde_json::from_str(&catalog_line).expect("parse catalog event");
    match catalog_ev {
        WorkerEvent::Response {
            request_id,
            ok,
            result,
            ..
        } => {
            assert_eq!(request_id.as_deref(), Some("ci-smoke"));
            assert!(ok, "catalog failed: {catalog_line}");
            let models = result.unwrap();
            assert!(models.as_array().is_some_and(|a| !a.is_empty()));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // 3. Rejects load of uninstalled model with ok: false (never auto-downloads).
    let load_cmd = WorkerCommand::Load {
        request_id: Some("load-missing".into()),
        generation: Some(1),
        options: Options {
            model: ModelId::Tiny,
            device: "cpu".into(),
            compute_type: "q8_0".into(),
            quantization: None,
            language: "auto".into(),
            threads: 1,
            vad: true,
        },
    };
    let mut load_json = serde_json::to_string(&load_cmd).unwrap();
    load_json.push('\n');
    stdin.write_all(load_json.as_bytes()).await.unwrap();
    stdin.flush().await.unwrap();

    let load_line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("timeout waiting for load response")
        .expect("read load")
        .expect("load line");
    let load_ev: WorkerEvent = serde_json::from_str(&load_line).expect("parse load event");
    match load_ev {
        WorkerEvent::Response {
            request_id,
            ok,
            message,
            ..
        } => {
            assert_eq!(request_id.as_deref(), Some("load-missing"));
            assert!(!ok, "expected load of uninstalled model to fail");
            assert!(message.is_some_and(|m| !m.is_empty()));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

#[tokio::test]
async fn api_worker_ready_and_mock_openai_transcription_test() {
    // Start a tiny local mock OpenAI transcription endpoint.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        // Read full HTTP request (including multipart body) until Content-Length satisfied.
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
            "text": "Olá do servidor mock!",
            "usage": { "type": "tokens", "input_tokens": 12, "output_tokens": 5, "total_tokens": 17 }
        }))
        .unwrap();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
        socket.write_all(&body).await.unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let mut child = Command::new(voztra_bin())
        .args(["--worker", "api", "--data-dir"])
        .arg(tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn api worker");

    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    let ready_line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("timeout waiting for api ready")
        .expect("read ready")
        .expect("ready line");
    let ready: WorkerEvent = serde_json::from_str(&ready_line).expect("parse ready event");
    assert!(
        matches!(ready, WorkerEvent::Ready { .. }),
        "got: {ready_line}"
    );

    let cmd = WorkerCommand::ApiTest {
        request_id: Some("mock-openai-test".into()),
        generation: Some(1),
        profile: EngineProfile {
            id: "mock".into(),
            name: "Mock OpenAI".into(),
            provider: EngineProvider::Openai,
            base_url: format!("http://{addr}/v1"),
            protocol: ApiProtocol::OpenaiTranscription,
            model: "gpt-4o-transcribe".into(),
            ..EngineProfile::default()
        },
        api_key: Some("sk-mock-key".into()),
    };
    let mut json_cmd = serde_json::to_string(&cmd).unwrap();
    json_cmd.push('\n');
    stdin.write_all(json_cmd.as_bytes()).await.unwrap();
    stdin.flush().await.unwrap();

    let result_line = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
        .await
        .expect("timeout waiting for api test result")
        .expect("read result")
        .expect("result line");
    let result_ev: WorkerEvent = serde_json::from_str(&result_line).expect("parse result event");
    match result_ev {
        WorkerEvent::ApiTestResult {
            request_id, test, ..
        } => {
            assert_eq!(request_id.as_deref(), Some("mock-openai-test"));
            assert_eq!(test.text, "Olá do servidor mock!");
            assert_eq!(test.model, "gpt-4o-transcribe");
        }
        other => panic!("unexpected event: {other:?}"),
    }

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    server.abort();
}
