//! In-process mock HTTP & WebSocket tests for all 6 Voztra remote protocols.
//! No external network is used; every server binds `127.0.0.1:0`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt, stream};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use voztra_protocol::{ApiProtocol, EngineProfile, InstructionMode, SegmentTiming, WorkerEvent};
use voztra_remote::{
    AudioChunk, BENCHMARK_WAV, CancellationToken, HTTP_ERROR_BODY_PREVIEW_CHARS, LiveSessionConfig,
    MAX_ERROR_CHARS, REDACTED_KEY_PLACEHOLDER, RemoteError, compose_instructions,
    encode_wav_16k_mono, list_models, merge_json, parse_interaction_text, run_chunked_http,
    run_live, sanitize_error, test_with_wav, transcribe_live, transcribe_wav, wav_to_pcm_16k_mono,
};

#[derive(Debug, Clone)]
struct RecordedHttpRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl RecordedHttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn body_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.body)
    }

    fn body_json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("valid JSON request body")
    }
}

#[derive(Debug, Clone)]
struct MockHttpResponse {
    status: u16,
    content_type: &'static str,
    extra_headers: Vec<(&'static str, &'static str)>,
    body: String,
}

impl MockHttpResponse {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            extra_headers: Vec::new(),
            body: value.to_string(),
        }
    }

    fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            extra_headers: Vec::new(),
            body: body.into(),
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Option<RecordedHttpRequest> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    let body_start = header_end + 4;
    while buf.len() - body_start < content_length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body_end = (body_start + content_length).min(buf.len());
    let body = buf[body_start..body_end].to_vec();

    Some(RecordedHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

async fn write_http_response(stream: &mut TcpStream, resp: &MockHttpResponse) {
    let reason = match resp.status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut raw = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        reason,
        resp.content_type,
        resp.body.len()
    );
    for (k, v) in &resp.extra_headers {
        raw.push_str(&format!("{k}: {v}\r\n"));
    }
    raw.push_str("\r\n");
    let _ = stream.write_all(raw.as_bytes()).await;
    let _ = stream.write_all(resp.body.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn spawn_http_server<F>(handler: F) -> (String, Arc<Mutex<Vec<RecordedHttpRequest>>>)
where
    F: Fn(&RecordedHttpRequest, usize) -> MockHttpResponse + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let counter = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let recorded_inner = Arc::clone(&recorded_clone);
            let counter_inner = Arc::clone(&counter);
            let handler_inner = Arc::clone(&handler);
            tokio::spawn(async move {
                if let Some(req) = read_http_request(&mut socket).await {
                    let idx = counter_inner.fetch_add(1, Ordering::SeqCst);
                    recorded_inner.lock().unwrap().push(req.clone());
                    let resp = handler_inner(&req, idx);
                    write_http_response(&mut socket, &resp).await;
                }
            });
        }
    });

    (format!("http://{addr}"), recorded)
}

fn sample_wav() -> Vec<u8> {
    let samples = vec![0.0f32; 1600]; // 100 ms of silence at 16 kHz
    encode_wav_16k_mono(&samples)
}

fn base_profile(base_url: String, protocol: ApiProtocol, model: &str) -> EngineProfile {
    EngineProfile {
        id: "test".to_string(),
        name: "Test".to_string(),
        base_url,
        protocol,
        model: model.to_string(),
        base_prompt: "Base prompt.".to_string(),
        instructions: "User rule.".to_string(),
        instruction_mode: Some(InstructionMode::User),
        ..EngineProfile::default()
    }
}

#[test]
fn recursive_merge_does_not_mutate_and_extra_wins() {
    let base = json!({
        "model": "gpt-4o",
        "nested": { "a": 1, "b": 2, "deep": { "x": true, "y": "old" } },
        "arr": [1, 2],
        "keep": "yes"
    });
    let mut extra = Map::new();
    extra.insert(
        "nested".to_string(),
        json!({ "b": 99, "c": 3, "deep": { "y": "new" } }),
    );
    extra.insert("arr".to_string(), json!([42]));
    extra.insert("override_null".to_string(), Value::Null);

    let merged = merge_json(&base, &extra);
    assert_eq!(base["nested"]["b"], json!(2));
    assert_eq!(merged["nested"]["a"], json!(1));
    assert_eq!(merged["nested"]["b"], json!(99));
    assert_eq!(merged["nested"]["c"], json!(3));
    assert_eq!(merged["nested"]["deep"]["x"], json!(true));
    assert_eq!(merged["nested"]["deep"]["y"], json!("new"));
    assert_eq!(merged["arr"], json!([42]));
    assert_eq!(merged["keep"], json!("yes"));
    assert_eq!(merged["override_null"], Value::Null);
}

#[test]
fn instruction_composition_and_defaults() {
    let mut p = base_profile("http://127.0.0.1".to_string(), ApiProtocol::OpenaiChat, "m");
    p.base_prompt = "  Base  ".to_string();
    p.instructions = "  Extra  ".to_string();
    p.instruction_mode = Some(InstructionMode::User);
    assert_eq!(compose_instructions(&p), "Base\n\nExtra");

    p.instruction_mode = Some(InstructionMode::System);
    assert_eq!(compose_instructions(&p), "Base\n\nExtra");

    p.instruction_mode = Some(InstructionMode::None);
    assert_eq!(compose_instructions(&p), "");

    p.instruction_mode = None;
    p.protocol = ApiProtocol::GeminiInteractions;
    assert_eq!(compose_instructions(&p), "");

    p.protocol = ApiProtocol::GeminiLive;
    assert_eq!(compose_instructions(&p), "");

    p.protocol = ApiProtocol::GeminiContent;
    assert_eq!(compose_instructions(&p), "Base\n\nExtra");
}

#[test]
fn error_sanitization_redacts_and_truncates() {
    let key = "sk-super-secret-123";
    let msg = format!("bad key {key} and again {key} {}", "é".repeat(2500));
    let safe = sanitize_error(&msg, key);
    assert!(!safe.contains(key));
    assert_eq!(safe.matches(REDACTED_KEY_PLACEHOLDER).count(), 2);
    assert_eq!(safe.chars().count(), MAX_ERROR_CHARS);
}

#[test]
fn benchmark_wav_converts_to_16k_mono_pcm() {
    let pcm = wav_to_pcm_16k_mono(BENCHMARK_WAV).expect("benchmark wav converts");
    let seconds = pcm.len() as f64 / 32_000.0;
    assert!(
        (seconds - 10.0).abs() < 0.05,
        "expected ~10s, got {seconds}"
    );
}

#[test]
fn parse_interaction_text_variants() {
    // steps/model_output/content ignores reasoning and tool results
    let steps_payload = json!({
        "status": "completed",
        "steps": [
            { "type": "reasoning", "content": [{ "type": "text", "text": "INTERNAL" }] },
            { "type": "tool_result", "content": [{ "type": "text", "text": "TOOL" }] },
            { "type": "model_output", "content": [
                { "type": "text", "text": "Olá " },
                { "type": "non_text", "text": "IGNORED" },
                { "type": "text", "text": "mundo" }
            ]}
        ]
    });
    assert_eq!(parse_interaction_text(&steps_payload).unwrap(), "Olá mundo");

    // outputs fallback
    let outputs_payload = json!({
        "status": "completed",
        "outputs": [
            { "type": "text", "text": "Fallback " },
            { "type": "text", "text": "text" }
        ]
    });
    assert_eq!(
        parse_interaction_text(&outputs_payload).unwrap(),
        "Fallback text"
    );

    // output_text shortcut
    let direct_payload = json!({ "status": "completed", "output_text": "Direct!" });
    assert_eq!(parse_interaction_text(&direct_payload).unwrap(), "Direct!");

    // incomplete status rejected
    let incomplete = json!({ "status": "in_progress", "output_text": "Partial" });
    assert!(matches!(
        parse_interaction_text(&incomplete),
        Err(RemoteError::IncompleteInteraction { status }) if status == "in_progress"
    ));
}

#[tokio::test]
async fn model_listing_pagination_gemini_and_openai() {
    let (gemini_url, gemini_reqs) = spawn_http_server(|req, idx| {
        if idx == 0 {
            MockHttpResponse::json(
                200,
                json!({
                    "models": [
                        { "name": "models/gemini-1", "displayName": "Gemini 1", "description": "First" },
                        { "name": "models/gemini-dup", "displayName": "Dup 1" }
                    ],
                    "nextPageToken": "tok-2"
                }),
            )
        } else {
            assert!(req.target.contains("pageToken=tok-2"));
            MockHttpResponse::json(
                200,
                json!({
                    "models": [
                        { "name": "models/gemini-dup", "displayName": "Dup 2" },
                        { "name": "models/gemini-2", "description": "Second" }
                    ]
                }),
            )
        }
    })
    .await;

    let gp = base_profile(gemini_url, ApiProtocol::GeminiContent, "gemini-1");
    let gmodels = list_models(&gp, "gkey-1").await.unwrap();
    assert_eq!(gmodels.len(), 3);
    assert_eq!(gmodels[0].id, "models/gemini-1");
    assert_eq!(gmodels[0].name, "Gemini 1");
    assert_eq!(gmodels[1].id, "models/gemini-dup");
    assert_eq!(gmodels[2].id, "models/gemini-2");
    assert_eq!(gmodels[2].name, "models/gemini-2");
    assert_eq!(
        gemini_reqs.lock().unwrap()[0].header("x-goog-api-key"),
        Some("gkey-1")
    );

    let (openai_url, openai_reqs) = spawn_http_server(|req, idx| {
        if idx == 0 {
            MockHttpResponse::json(
                200,
                json!({
                    "data": [
                        { "id": "m1", "description": "One" },
                        { "id": "m2" }
                    ],
                    "has_more": true
                }),
            )
        } else {
            assert!(req.target.contains("after=m2"));
            MockHttpResponse::json(
                200,
                json!({
                    "data": [
                        { "id": "m2" },
                        { "id": "m3", "description": "Three" }
                    ],
                    "has_more": false
                }),
            )
        }
    })
    .await;

    let op = base_profile(openai_url, ApiProtocol::OpenaiTranscription, "");
    let omodels = list_models(&op, "okey-1").await.unwrap();
    assert_eq!(omodels.len(), 3);
    assert_eq!(omodels[0].id, "m1");
    assert_eq!(omodels[1].id, "m2");
    assert_eq!(omodels[2].id, "m3");
    assert_eq!(
        openai_reqs.lock().unwrap()[0].header("authorization"),
        Some("Bearer okey-1")
    );
}

#[tokio::test]
async fn model_listing_rejects_over_100_pages() {
    let (url, reqs) = spawn_http_server(|_, _| {
        MockHttpResponse::json(
            200,
            json!({
                "models": [{ "name": "models/loop" }],
                "nextPageToken": "always"
            }),
        )
    })
    .await;
    let p = base_profile(url, ApiProtocol::GeminiContent, "m");
    let err = list_models(&p, "k").await.unwrap_err();
    assert!(matches!(err, RemoteError::TooManyPages(100)));
    assert_eq!(reqs.lock().unwrap().len(), 100);
}

#[tokio::test]
async fn openai_transcription_multipart_json_text_and_local_no_auth() {
    let (url, reqs) = spawn_http_server(|req, _| {
        let body = req.body_str();
        if body.contains("name=\"response_format\"\r\n\r\ntext") {
            MockHttpResponse::text(200, "Texto puro local")
        } else {
            MockHttpResponse::json(
                200,
                json!({
                    "text": "Olá JSON",
                    "usage": { "input_tokens": 10, "output_tokens": 4, "total_tokens": 14 }
                }),
            )
        }
    })
    .await;

    let mut p = base_profile(url.clone(), ApiProtocol::OpenaiTranscription, "whisper-1");
    p.temperature = Some(0.2);
    p.advanced.insert("vad_filter".to_string(), json!(true));
    p.advanced
        .insert("timestamp_granularities".to_string(), json!(["segment"]));
    p.advanced.insert("extra_obj".to_string(), json!({"a": 1}));

    let res = transcribe_wav(&p, "", &sample_wav()).await.unwrap();
    assert_eq!(res.text, "Olá JSON");
    assert_eq!(res.usage.as_ref().unwrap().total_tokens, Some(14));

    let first = reqs.lock().unwrap()[0].clone();
    assert_eq!(first.method, "POST");
    assert_eq!(first.target, "/audio/transcriptions");
    assert!(first.header("authorization").is_none()); // empty key omits header
    let body = first.body_str();
    assert!(body.contains("filename=\"audio.wav\""));
    assert!(body.contains("Content-Type: audio/wav"));
    assert!(body.contains("true"));
    assert!(body.contains("[\"segment\"]"));
    assert!(body.contains("{\"a\":1}"));

    // response_format = "text"
    p.advanced
        .insert("response_format".to_string(), json!("text"));
    let text_res = transcribe_wav(&p, "sk-local", &sample_wav()).await.unwrap();
    assert_eq!(text_res.text, "Texto puro local");
    assert!(text_res.usage.is_none());
    assert_eq!(
        reqs.lock().unwrap()[1].header("authorization"),
        Some("Bearer sk-local")
    );
}

#[tokio::test]
async fn openai_chat_instruction_modes_and_merge() {
    let (url, reqs) = spawn_http_server(|_, _| {
        MockHttpResponse::json(
            200,
            json!({
                "choices": [{ "message": { "content": "Chat transcrito" } }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 5, "total_tokens": 25 }
            }),
        )
    })
    .await;

    let mut p = base_profile(url, ApiProtocol::OpenaiChat, "gpt-4o-audio-preview");
    p.instruction_mode = Some(InstructionMode::System);
    p.temperature = Some(0.0);
    p.advanced.insert("seed".to_string(), json!(7));

    let res = transcribe_wav(&p, "sk-chat", &sample_wav()).await.unwrap();
    assert_eq!(res.text, "Chat transcrito");
    assert_eq!(res.usage.as_ref().unwrap().input_tokens, Some(20));

    let b0 = reqs.lock().unwrap()[0].body_json();
    assert_eq!(b0["stream"], json!(false));
    assert_eq!(b0["seed"], json!(7));
    assert_eq!(b0["messages"][0]["role"], json!("system"));
    assert_eq!(
        b0["messages"][0]["content"],
        json!("Base prompt.\n\nUser rule.")
    );
    assert_eq!(
        b0["messages"][1]["content"][0]["type"],
        json!("input_audio")
    );
    assert_eq!(
        b0["messages"][1]["content"][0]["input_audio"]["format"],
        json!("wav")
    );

    // User mode
    p.instruction_mode = Some(InstructionMode::User);
    transcribe_wav(&p, "sk-chat", &sample_wav()).await.unwrap();
    let b1 = reqs.lock().unwrap()[1].body_json();
    assert_eq!(b1["messages"][0]["role"], json!("user"));
    assert_eq!(b1["messages"][0]["content"][0]["type"], json!("text"));
    assert_eq!(
        b1["messages"][0]["content"][1]["type"],
        json!("input_audio")
    );

    // None mode
    p.instruction_mode = Some(InstructionMode::None);
    transcribe_wav(&p, "sk-chat", &sample_wav()).await.unwrap();
    let b2 = reqs.lock().unwrap()[2].body_json();
    assert_eq!(b2["messages"].as_array().unwrap().len(), 1);
    assert_eq!(b2["messages"][0]["content"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn gemini_content_encodes_model_skips_thought_and_supports_modes() {
    let (url, reqs) = spawn_http_server(|_, idx| {
        if idx == 2 {
            MockHttpResponse::json(
                200,
                json!({ "promptFeedback": { "blockReason": "SAFETY" } }),
            )
        } else {
            MockHttpResponse::json(
                200,
                json!({
                    "candidates": [{
                        "content": {
                            "parts": [
                                { "text": "THINKING", "thought": true },
                                { "text": "Gemini " },
                                { "text": "ok" }
                            ]
                        }
                    }],
                    "usageMetadata": {
                        "promptTokenCount": 12,
                        "candidatesTokenCount": 3,
                        "totalTokenCount": 15
                    }
                }),
            )
        }
    })
    .await;

    let mut p = base_profile(url, ApiProtocol::GeminiContent, "models/gemini-2.5-flash");
    p.instruction_mode = Some(InstructionMode::System);
    p.temperature = Some(0.1);
    p.advanced.insert(
        "generationConfig".to_string(),
        json!({ "maxOutputTokens": 256 }),
    );

    let res = transcribe_wav(&p, "g-secret", &sample_wav()).await.unwrap();
    assert_eq!(res.text, "Gemini ok");
    assert_eq!(res.usage.as_ref().unwrap().total_tokens, Some(15));

    let r0 = reqs.lock().unwrap()[0].clone();
    assert_eq!(r0.target, "/models/gemini-2.5-flash:generateContent");
    assert_eq!(r0.header("x-goog-api-key"), Some("g-secret"));
    assert!(r0.header("authorization").is_none());
    let b0 = r0.body_json();
    assert_eq!(
        b0["systemInstruction"]["parts"][0]["text"],
        json!("Base prompt.\n\nUser rule.")
    );
    assert_eq!(b0["generationConfig"]["temperature"], json!(0.1));
    assert_eq!(b0["generationConfig"]["maxOutputTokens"], json!(256));

    // User mode
    p.instruction_mode = Some(InstructionMode::User);
    transcribe_wav(&p, "g-secret", &sample_wav()).await.unwrap();
    let b1 = reqs.lock().unwrap()[1].body_json();
    assert_eq!(
        b1["contents"][0]["parts"][0]["text"],
        json!("Base prompt.\n\nUser rule.")
    );
    assert_eq!(
        b1["contents"][0]["parts"][1]["inlineData"]["mimeType"],
        json!("audio/wav")
    );

    // promptFeedback error
    let err = transcribe_wav(&p, "g-secret", &sample_wav())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("SAFETY"));
}

#[tokio::test]
async fn gemini_interactions_steps_outputs_and_incomplete_status() {
    let (url, reqs) = spawn_http_server(|_, idx| match idx {
        0 => MockHttpResponse::json(
            200,
            json!({
                "status": "completed",
                "steps": [
                    { "type": "reasoning", "content": [{ "type": "text", "text": "secret" }] },
                    { "type": "model_output", "content": [{ "type": "text", "text": "Via steps" }] }
                ],
                "usage": { "total_input_tokens": 9, "total_output_tokens": 2, "total_tokens": 11 }
            }),
        ),
        1 => MockHttpResponse::json(
            200,
            json!({
                "status": "completed",
                "outputs": [{ "type": "text", "text": "Via outputs" }]
            }),
        ),
        _ => MockHttpResponse::json(200, json!({ "status": "requires_action" })),
    })
    .await;

    let mut p = base_profile(url, ApiProtocol::GeminiInteractions, "models/gemini-audio");
    p.instruction_mode = Some(InstructionMode::System);

    let r0 = transcribe_wav(&p, "gi-key", &sample_wav()).await.unwrap();
    assert_eq!(r0.text, "Via steps");
    assert_eq!(r0.usage.as_ref().unwrap().total_tokens, Some(11));
    let req0 = reqs.lock().unwrap()[0].clone();
    assert_eq!(req0.target, "/interactions");
    assert_eq!(req0.header("x-goog-api-key"), Some("gi-key"));
    let b0 = req0.body_json();
    assert_eq!(b0["model"], json!("gemini-audio"));
    assert_eq!(b0["store"], json!(false));
    assert_eq!(
        b0["system_instruction"],
        json!("Base prompt.\n\nUser rule.")
    );

    p.instruction_mode = Some(InstructionMode::None);
    let r1 = transcribe_wav(&p, "gi-key", &sample_wav()).await.unwrap();
    assert_eq!(r1.text, "Via outputs");

    let err = transcribe_wav(&p, "gi-key", &sample_wav())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        RemoteError::IncompleteInteraction { status } if status == "requires_action"
    ));
}

#[tokio::test]
async fn http_200_empty_text_errors_and_no_retries_with_redaction() {
    let key = "sk-leak-check-999";
    let (empty_url, empty_reqs) =
        spawn_http_server(|_, _| MockHttpResponse::json(200, json!({ "text": "   " }))).await;
    let ep = base_profile(empty_url, ApiProtocol::OpenaiTranscription, "whisper-1");
    let err = transcribe_wav(&ep, key, &sample_wav()).await.unwrap_err();
    assert!(matches!(err, RemoteError::EmptyResponse(_)));
    assert_eq!(empty_reqs.lock().unwrap().len(), 1);

    let long_body = format!("echo {key} {}", "x".repeat(2500));
    let (err_url, err_reqs) =
        spawn_http_server(move |_, _| MockHttpResponse::text(500, long_body.clone())).await;
    let ep2 = base_profile(err_url, ApiProtocol::OpenaiTranscription, "whisper-1");
    let err2 = transcribe_wav(&ep2, key, &sample_wav()).await.unwrap_err();
    match err2 {
        RemoteError::Http { status, body } => {
            assert_eq!(status, 500);
            assert!(!body.contains(key));
            assert!(body.contains(REDACTED_KEY_PLACEHOLDER));
            assert_eq!(body.chars().count(), HTTP_ERROR_BODY_PREVIEW_CHARS);
        }
        other => panic!("expected Http error, got {other:?}"),
    }
    assert_eq!(err_reqs.lock().unwrap().len(), 1); // NO paid retries

    // Redirect is not followed
    let (redir_url, redir_reqs) = spawn_http_server(|_, _| MockHttpResponse {
        status: 302,
        content_type: "text/plain",
        extra_headers: vec![("Location", "http://127.0.0.1:1/never")],
        body: "redirecting".to_string(),
    })
    .await;
    let ep3 = base_profile(redir_url, ApiProtocol::OpenaiTranscription, "whisper-1");
    let err3 = transcribe_wav(&ep3, key, &sample_wav()).await.unwrap_err();
    assert!(matches!(err3, RemoteError::Http { status: 302, .. }));
    assert_eq!(redir_reqs.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn openai_live_strict_commit_order_and_cancellation() {
    let seen_auth = Arc::new(Mutex::new(None));
    let seen_auth_srv = Arc::clone(&seen_auth);
    let seen_setup = Arc::new(Mutex::new(None));
    let seen_setup_srv = Arc::clone(&seen_setup);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
            let auth = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .map(ToString::to_string);
            *seen_auth_srv.lock().unwrap() = auth;
            Ok(resp)
        })
        .await
        .unwrap();

        let (mut tx, mut rx) = ws.split();
        let first = rx.next().await.unwrap().unwrap().into_text().unwrap();
        let setup_val: Value = serde_json::from_str(&first).unwrap();
        *seen_setup_srv.lock().unwrap() = Some(setup_val);

        tx.send(Message::Text(
            json!({"type": "session.updated"}).to_string().into(),
        ))
        .await
        .unwrap();

        let mut commit_ids = Vec::new();
        while let Some(Ok(msg)) = rx.next().await {
            let Ok(text) = msg.into_text() else { continue };
            let data: Value = serde_json::from_str(&text).unwrap();
            if data["type"] == "input_audio_buffer.commit" {
                let id = format!("item_{}", commit_ids.len() + 1);
                commit_ids.push(id.clone());
                tx.send(Message::Text(
                    json!({"type": "input_audio_buffer.committed", "item_id": id})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                if commit_ids.len() == 2 {
                    // Send completed events OUT OF ORDER: item_2 before item_1!
                    tx.send(Message::Text(
                        json!({
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": "item_2",
                            "transcript": "Segundo"
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    tx.send(Message::Text(
                        json!({
                            "type": "conversation.item.input_audio_transcription.delta",
                            "item_id": "item_1",
                            "delta": "Pri"
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    tx.send(Message::Text(
                        json!({"usage": {"input_tokens": 30, "output_tokens": 8, "total_tokens": 38}})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                    tx.send(Message::Text(
                        json!({
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": "item_1",
                            "transcript": "Primeiro"
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    break;
                }
            }
        }
    });

    let mut p = base_profile(
        format!("http://{addr}"),
        ApiProtocol::OpenaiLive,
        "gpt-4o-transcribe",
    );
    p.advanced.insert("custom_opt".to_string(), json!(123));

    // 2 chunks of 0.2s each (6400 bytes), commit_interval = 0.2s => 2 commits
    let chunks = stream::iter(vec![vec![0u8; 6400], vec![0u8; 6400]]);
    let cfg = LiveSessionConfig {
        pace_realtime: false,
        commit_interval_seconds: 0.2,
        setup_timeout: Duration::from_secs(5),
        final_timeout: Duration::from_secs(5),
        ..LiveSessionConfig::default()
    };

    let res = transcribe_live(
        &p,
        "oa-live-key",
        chunks,
        CancellationToken::new(),
        cfg,
        |_| {},
    )
    .await
    .unwrap();

    assert!(!res.cancelled);
    assert_eq!(res.text, "Primeiro\nSegundo");
    assert_eq!(res.segments.len(), 2);
    assert_eq!(res.segments[0].timing, Some(SegmentTiming::Approximate));
    assert_eq!(res.segments[1].timing, Some(SegmentTiming::Approximate));
    assert_eq!(
        seen_auth.lock().unwrap().as_deref(),
        Some("Bearer oa-live-key")
    );
    let setup = seen_setup.lock().unwrap().clone().unwrap();
    assert_eq!(setup["type"], json!("session.update"));
    assert_eq!(setup["session"]["custom_opt"], json!(123));
    assert_eq!(res.usages[0].total_tokens, Some(38));
}

#[tokio::test]
async fn openai_live_failed_event_redacts_api_key_and_cancel_preserves_finals() {
    let secret = "sk-ws-secret-777";
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        // Conn 1: sends *.failed containing secret
        {
            let (s, _) = listener.accept().await.unwrap();
            let mut ws = accept_hdr_async(s, |_: &Request, r: Response| Ok(r))
                .await
                .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                json!({"type": "session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                json!({
                    "type": "conversation.item.input_audio_transcription.failed",
                    "error": { "message": format!("boom {secret}") }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        }
        // Conn 2: sends one completed segment, then waits while client cancels
        {
            let (s, _) = listener.accept().await.unwrap();
            let mut ws = accept_hdr_async(s, |_: &Request, r: Response| Ok(r))
                .await
                .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                json!({"type": "session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Ok(t) = msg.into_text()
                    && t.contains("input_audio_buffer.commit")
                {
                    ws.send(Message::Text(
                        json!({"type": "input_audio_buffer.committed", "item_id": "keep_1"})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                    ws.send(Message::Text(
                        json!({
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": "keep_1",
                            "transcript": "Preservado"
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    break;
                }
            }
        }
    });

    let p = base_profile(
        format!("http://{addr}"),
        ApiProtocol::OpenaiLive,
        "gpt-4o-transcribe",
    );
    let cfg = LiveSessionConfig {
        commit_interval_seconds: 0.1,
        setup_timeout: Duration::from_secs(5),
        final_timeout: Duration::from_secs(5),
        ..LiveSessionConfig::default()
    };

    let err = transcribe_live(
        &p,
        secret,
        stream::iter(vec![vec![0u8; 3200]]),
        CancellationToken::new(),
        cfg.clone(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(!err.to_string().contains(secret));
    assert!(err.to_string().contains(REDACTED_KEY_PLACEHOLDER));

    // Cancellation preserves already-received final
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    let pending_stream = stream::unfold(0u8, |state| async move {
        if state == 0 {
            Some((vec![0u8; 3200], 1))
        } else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            None
        }
    });
    let res = run_live(
        &p,
        secret,
        "job-cancel",
        Box::pin(pending_stream),
        cancel,
        cfg,
        move |ev| {
            if matches!(ev, WorkerEvent::Segment { .. }) {
                cancel_trigger.cancel();
            }
        },
    )
    .await
    .unwrap();
    assert!(res.cancelled);
    assert_eq!(res.text, "Preservado");
}

#[tokio::test]
async fn gemini_live_setup_input_transcription_model_turn_and_session_split() {
    let seen_key = Arc::new(Mutex::new(None));
    let seen_key_srv = Arc::clone(&seen_key);
    let session_count = Arc::new(AtomicUsize::new(0));
    let session_count_srv = Arc::clone(&session_count);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let sk = Arc::clone(&seen_key_srv);
            let sc = Arc::clone(&session_count_srv);
            let idx = sc.fetch_add(1, Ordering::SeqCst);
            let mut ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                let k = req
                    .headers()
                    .get("x-goog-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(ToString::to_string);
                *sk.lock().unwrap() = k;
                Ok(resp)
            })
            .await
            .unwrap();

            let setup = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let setup_json: Value = serde_json::from_str(&setup).unwrap();
            assert!(
                setup_json["setup"]["model"]
                    .as_str()
                    .unwrap()
                    .starts_with("models/")
            );
            assert_eq!(
                setup_json["setup"]["systemInstruction"]["parts"][0]["text"],
                json!("Base prompt.\n\nUser rule.")
            );

            ws.send(Message::Text(
                json!({"setupComplete": {}}).to_string().into(),
            ))
            .await
            .unwrap();

            while let Some(Ok(msg)) = ws.next().await {
                let Ok(text) = msg.into_text() else { continue };
                let data: Value = serde_json::from_str(&text).unwrap();
                if data["realtimeInput"]["audioStreamEnd"] == json!(true) {
                    if idx == 0 {
                        ws.send(Message::Text(
                            json!({
                                "serverContent": {
                                    "inputTranscription": { "text": "Sessão 1" },
                                    "turnComplete": true
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await
                        .unwrap();
                    } else {
                        ws.send(Message::Text(
                            json!({
                                "serverContent": {
                                    "modelTurn": {
                                        "parts": [
                                            { "text": "pensando", "thought": true },
                                            { "text": "Sessão 2" }
                                        ]
                                    },
                                    "turnComplete": true
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await
                        .unwrap();
                    }
                    break;
                }
            }
        }
    });

    let mut p = base_profile(
        format!("http://{addr}"),
        ApiProtocol::GeminiLive,
        "gemini-2.5-flash",
    );
    p.instruction_mode = Some(InstructionMode::System);
    let cfg = LiveSessionConfig {
        pace_realtime: false,
        session_max_seconds: 0.1, // force 2 sessions for 2x 0.1s chunks
        setup_timeout: Duration::from_secs(5),
        final_timeout: Duration::from_secs(5),
        ..LiveSessionConfig::default()
    };

    let res = transcribe_live(
        &p,
        "gem-live-key",
        stream::iter(vec![vec![0u8; 3200], vec![0u8; 3200]]),
        CancellationToken::new(),
        cfg,
        |_| {},
    )
    .await
    .unwrap();

    assert!(!res.cancelled);
    assert_eq!(res.text, "Sessão 1\nSessão 2");
    assert_eq!(session_count.load(Ordering::SeqCst), 2);
    assert_eq!(seen_key.lock().unwrap().as_deref(), Some("gem-live-key"));
}

#[tokio::test]
async fn live_empty_non_cancelled_returns_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(s, |_: &Request, r: Response| Ok(r))
            .await
            .unwrap();
        let _ = ws.next().await;
        ws.send(Message::Text(
            json!({"setupComplete": {}}).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Ok(t) = msg.into_text()
                && t.contains("audioStreamEnd")
            {
                ws.send(Message::Text(
                    json!({"serverContent": {"turnComplete": true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                break;
            }
        }
    });

    let mut p = base_profile(
        format!("http://{addr}"),
        ApiProtocol::GeminiLive,
        "gemini-2.5-flash",
    );
    p.instruction_mode = Some(InstructionMode::None);
    let err = transcribe_live(
        &p,
        "k",
        stream::iter(vec![vec![0u8; 3200]]),
        CancellationToken::new(),
        LiveSessionConfig::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, RemoteError::EmptyResponse(_)));
}

#[tokio::test]
async fn runner_chunked_http_and_test_with_wav() {
    let (url, _) = spawn_http_server(|_, idx| {
        MockHttpResponse::json(
            200,
            json!({
                "text": format!("Bloco {}", idx + 1),
                "usage": { "input_tokens": 5, "output_tokens": 2, "total_tokens": 7 }
            }),
        )
    })
    .await;

    let p = base_profile(url, ApiProtocol::OpenaiTranscription, "whisper-1");
    let chunks = vec![
        AudioChunk {
            offset: 0.0,
            wav_bytes: sample_wav(),
            chunk_duration: 1.0,
            total_duration: Some(2.0),
        },
        AudioChunk {
            offset: 1.0,
            wav_bytes: sample_wav(),
            chunk_duration: 1.0,
            total_duration: Some(2.0),
        },
    ];
    let mut events = Vec::new();
    let summary = run_chunked_http(&p, "k", "job-1", chunks, CancellationToken::new(), |ev| {
        events.push(ev);
    })
    .await
    .unwrap();

    assert!(!summary.cancelled);
    assert_eq!(summary.text, "Bloco 1\nBloco 2");
    assert_eq!(summary.usage.as_ref().unwrap().total_tokens, Some(14));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, WorkerEvent::Segment { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, WorkerEvent::Complete { .. }))
    );

    let test_res = test_with_wav(&p, "k", BENCHMARK_WAV).await.unwrap();
    assert_eq!(test_res.text, "Bloco 3");
    assert_eq!(test_res.model, "whisper-1");
}
