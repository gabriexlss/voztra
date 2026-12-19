//! Live WebSocket transcription protocols (`openai-live` and `gemini-live`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, Stream, StreamExt};
use serde_json::{Map, Value, json};
use tokio::time::timeout;
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use voztra_protocol::{ApiProtocol, ApiUsageRecord, EngineProfile, InstructionMode, Segment};

use crate::common::{
    CONNECT_TIMEOUT, CancellationToken, RemoteError, auth_header, compose_instructions,
    effective_instruction_mode, encode_base64, make_approximate_segment, merge_object,
    parse_usage_record, resample_pcm_16_to_24, sanitize_error, validate_base_url,
    validate_live_url, validate_profile,
};

/// Maximum duration per WebSocket connection (4 minutes leaves margin below Gemini's 10m limit).
pub const LIVE_SESSION_MAX_SECONDS: f64 = 240.0;

/// Timeout waiting for `setupComplete` or `session.updated`.
pub const LIVE_SETUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Timeout waiting for final transcript acknowledgement after sending end-of-stream.
pub const LIVE_FINAL_TIMEOUT: Duration = Duration::from_secs(60);

/// OpenAI Live commit cadence while streaming PCM chunks.
pub const OPENAI_COMMIT_INTERVAL_SECONDS: f64 = 5.0;

/// Minimum trailing audio duration to commit at EOF / session split for OpenAI Live.
pub const OPENAI_MIN_TRAILING_COMMIT_SECONDS: f64 = 0.1;

/// Byte rate of 16 kHz mono signed 16-bit little-endian PCM.
pub const PCM_16K_BYTES_PER_SECOND: f64 = 32_000.0;

/// Standard frame slice size (100 ms at 16 kHz mono s16le).
pub const PCM_CHUNK_BYTES: usize = 3_200;

/// Maximum incoming WebSocket message size (4 MiB, matching v1.5).
pub const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Configuration knobs for a Live WebSocket transcription session.
#[derive(Debug, Clone)]
pub struct LiveSessionConfig {
    /// Sleep between PCM chunks to pace file playback at realtime speed.
    pub pace_realtime: bool,
    /// Maximum audio seconds sent per WebSocket connection before splitting cleanly.
    pub session_max_seconds: f64,
    /// Setup acknowledgement timeout.
    pub setup_timeout: Duration,
    /// Final transcript acknowledgement timeout after end-of-audio.
    pub final_timeout: Duration,
    /// OpenAI commit interval in audio seconds.
    pub commit_interval_seconds: f64,
}

impl Default for LiveSessionConfig {
    fn default() -> Self {
        Self {
            pace_realtime: false,
            session_max_seconds: LIVE_SESSION_MAX_SECONDS,
            setup_timeout: LIVE_SETUP_TIMEOUT,
            final_timeout: LIVE_FINAL_TIMEOUT,
            commit_interval_seconds: OPENAI_COMMIT_INTERVAL_SECONDS,
        }
    }
}

/// Incremental events emitted while transcribing over a Live WebSocket.
#[derive(Debug, Clone)]
pub enum LiveEvent {
    Stage(String),
    Partial(String),
    Segment(Segment),
    Progress { processed: f64, elapsed: f64 },
    Usage(ApiUsageRecord),
}

/// Final outcome of a Live WebSocket transcription run.
#[derive(Debug, Clone)]
pub struct LiveResult {
    pub cancelled: bool,
    pub text: String,
    pub segments: Vec<Segment>,
    pub usages: Vec<ApiUsageRecord>,
    pub elapsed: f64,
    pub model: String,
}

/// Resolves the WebSocket URL for a Live engine profile.
///
/// Uses `profile.live_url` when configured, otherwise derives `ws`/`wss` from `profile.base_url`.
pub fn resolve_live_url(profile: &EngineProfile) -> Result<String, RemoteError> {
    if !profile.live_url.trim().is_empty() {
        return Ok(validate_live_url(&profile.live_url)?.to_string());
    }
    let mut parsed = validate_base_url(&profile.base_url)?;
    let ws_scheme = if parsed.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    parsed
        .set_scheme(ws_scheme)
        .map_err(|()| RemoteError::Validation("URL Live inválida.".to_string()))?;

    match profile.protocol {
        ApiProtocol::GeminiLive => {
            parsed.set_path(
                "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent",
            );
            parsed.set_query(None);
        }
        ApiProtocol::OpenaiLive => {
            let new_path = format!("{}/realtime", parsed.path().trim_end_matches('/'));
            parsed.set_path(&new_path);
            parsed.set_query(Some("intent=transcription"));
        }
        _ => {
            return Err(RemoteError::Validation(
                "Protocolo informado não é Live WebSocket.".to_string(),
            ));
        }
    }
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

/// Builds the initial setup JSON frame for `gemini-live` or `openai-live`.
pub fn build_setup_payload(profile: &EngineProfile) -> Value {
    let prompt = compose_instructions(profile);
    if profile.protocol == ApiProtocol::GeminiLive {
        let model_id = profile
            .model
            .trim()
            .strip_prefix("models/")
            .unwrap_or(profile.model.trim());
        let mut generation_config = Map::new();
        generation_config.insert("responseModalities".to_string(), json!(["TEXT"]));
        if let Some(temp) = profile.temperature {
            generation_config.insert("temperature".to_string(), json!(temp));
        }
        let mut setup = Map::new();
        setup.insert(
            "model".to_string(),
            Value::String(format!("models/{model_id}")),
        );
        setup.insert(
            "generationConfig".to_string(),
            Value::Object(generation_config),
        );
        setup.insert("inputAudioTranscription".to_string(), json!({}));
        if !prompt.is_empty() {
            setup.insert(
                "systemInstruction".to_string(),
                json!({"parts": [{"text": prompt}]}),
            );
        }
        json!({ "setup": merge_object(&setup, &profile.advanced) })
    } else {
        let mut transcription = Map::new();
        transcription.insert(
            "model".to_string(),
            Value::String(profile.model.trim().to_string()),
        );
        if !prompt.is_empty() {
            transcription.insert("prompt".to_string(), Value::String(prompt));
        }
        let mut session = Map::new();
        session.insert(
            "type".to_string(),
            Value::String("transcription".to_string()),
        );
        session.insert(
            "audio".to_string(),
            json!({
                "input": {
                    "format": {"type": "audio/pcm", "rate": 24000},
                    "transcription": transcription,
                    "turn_detection": Value::Null,
                }
            }),
        );
        if let Some(temp) = profile.temperature {
            session.insert("temperature".to_string(), json!(temp));
        }
        json!({
            "type": "session.update",
            "session": merge_object(&session, &profile.advanced),
        })
    }
}

/// Streams 16 kHz mono s16le PCM byte chunks over a Live WebSocket session.
///
/// Splits connections automatically every `config.session_max_seconds` (4 minutes default),
/// emits OpenAI finals strictly in `input_audio_buffer.committed` order, supports graceful
/// cancellation preserving already-received segments, and errors on empty non-cancelled output.
pub async fn transcribe_live<S, F>(
    profile: &EngineProfile,
    api_key: &str,
    mut pcm_chunks: S,
    cancel: CancellationToken,
    config: LiveSessionConfig,
    mut on_event: F,
) -> Result<LiveResult, RemoteError>
where
    S: Stream<Item = Vec<u8>> + Unpin,
    F: FnMut(LiveEvent),
{
    let result = transcribe_live_inner(
        profile,
        api_key,
        &mut pcm_chunks,
        &cancel,
        &config,
        &mut on_event,
    )
    .await;
    result.map_err(|err| err.sanitized(api_key))
}

async fn transcribe_live_inner<S, F>(
    profile: &EngineProfile,
    api_key: &str,
    pcm_chunks: &mut S,
    cancel: &CancellationToken,
    config: &LiveSessionConfig,
    on_event: &mut F,
) -> Result<LiveResult, RemoteError>
where
    S: Stream<Item = Vec<u8>> + Unpin,
    F: FnMut(LiveEvent),
{
    validate_profile(profile)?;
    if !profile.protocol.is_live() {
        return Err(RemoteError::Validation(
            "Protocolo HTTP não suporta sessão Live WebSocket.".to_string(),
        ));
    }
    let gemini = profile.protocol == ApiProtocol::GeminiLive;
    let prompt = compose_instructions(profile);
    if gemini
        && !prompt.is_empty()
        && effective_instruction_mode(profile) != InstructionMode::System
    {
        return Err(RemoteError::Validation(
            "Gemini Live: escolha sem instruções para transcrição dedicada ou sistema para modelos compatíveis."
                .to_string(),
        ));
    }

    let ws_url = resolve_live_url(profile)?;
    let started = Instant::now();
    let mut position = 0.0f64;
    let mut texts: Vec<String> = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();
    let mut usages: Vec<ApiUsageRecord> = Vec::new();
    let mut pending_buffer: VecDeque<u8> = VecDeque::new();
    let mut stream_exhausted = false;

    while !cancel.is_cancelled() {
        let first_slice = next_pcm_slice(
            pcm_chunks,
            &mut pending_buffer,
            &mut stream_exhausted,
            cancel,
        )
        .await;
        let Some(first_chunk) = first_slice else {
            break;
        };

        on_event(LiveEvent::Stage("Conectando à sessão Live…".to_string()));

        let mut request = ws_url
            .as_str()
            .into_client_request()
            .map_err(|e| RemoteError::WebSocket(sanitize_error(&e.to_string(), api_key)))?;
        if let Some((name, value)) = auth_header(profile.protocol, api_key) {
            let hname = HeaderName::from_static(name);
            let mut hval = HeaderValue::from_str(&value)
                .map_err(|e| RemoteError::Validation(sanitize_error(&e.to_string(), api_key)))?;
            hval.set_sensitive(true);
            request.headers_mut().insert(hname, hval);
        }

        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
        ws_config.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);

        let connect_fut = connect_async_with_config(request, Some(ws_config), false);
        let (ws_stream, _) = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            res = timeout(CONNECT_TIMEOUT, connect_fut) => {
                match res {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(e)) => return Err(RemoteError::WebSocket(sanitize_error(&e.to_string(), api_key))),
                    Err(_) => return Err(RemoteError::Timeout("Tempo esgotado ao conectar à sessão Live.".to_string())),
                }
            }
        };

        let (mut ws_tx, mut ws_rx) = ws_stream.split();

        let setup_payload = build_setup_payload(profile);
        let setup_text = serde_json::to_string(&setup_payload)
            .map_err(|e| RemoteError::Protocol(e.to_string()))?;
        ws_tx
            .send(Message::Text(setup_text.into()))
            .await
            .map_err(|e| RemoteError::WebSocket(sanitize_error(&e.to_string(), api_key)))?;

        // Wait for setup confirmation before streaming audio.
        let setup_ok =
            wait_for_setup(&mut ws_rx, gemini, cancel, config.setup_timeout, api_key).await?;
        if !setup_ok {
            let _ = ws_tx.close().await;
            break;
        }

        on_event(LiveEvent::Stage(
            "Transcrevendo pela conexão Live…".to_string(),
        ));

        let session_state = run_single_session(
            &mut ws_tx,
            &mut ws_rx,
            pcm_chunks,
            &mut pending_buffer,
            &mut stream_exhausted,
            first_chunk,
            position,
            profile,
            gemini,
            cancel,
            config,
            started,
            &mut texts,
            &mut segments,
            &mut usages,
            on_event,
        )
        .await;

        let _ = ws_tx.close().await;
        position = session_state?;
        if stream_exhausted {
            break;
        }
    }

    let cancelled = cancel.is_cancelled();
    if !cancelled && texts.is_empty() {
        return Err(RemoteError::EmptyResponse(
            "O servidor Live não retornou texto para o áudio enviado.".to_string(),
        ));
    }

    Ok(LiveResult {
        cancelled,
        text: texts.join("\n"),
        segments,
        usages,
        elapsed: started.elapsed().as_secs_f64(),
        model: profile.model.clone(),
    })
}

async fn wait_for_setup<R>(
    ws_rx: &mut R,
    gemini: bool,
    cancel: &CancellationToken,
    setup_timeout: Duration,
    api_key: &str,
) -> Result<bool, RemoteError>
where
    R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let deadline = tokio::time::Instant::now() + setup_timeout;
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(false),
            msg_opt = timeout(deadline.saturating_duration_since(tokio::time::Instant::now()), ws_rx.next()) => {
                let msg = match msg_opt {
                    Ok(Some(Ok(m))) => m,
                    Ok(Some(Err(e))) => return Err(RemoteError::WebSocket(sanitize_error(&e.to_string(), api_key))),
                    Ok(None) => return Err(RemoteError::WebSocket("Conexão Live encerrada antes da confirmação de configuração.".to_string())),
                    Err(_) => return Err(RemoteError::Timeout("O servidor Live não confirmou a configuração em 30 segundos.".to_string())),
                };
                let Some(text) = message_as_text(msg) else {
                    continue;
                };
                let data: Value = serde_json::from_str(&text)
                    .map_err(|e| RemoteError::Protocol(sanitize_error(&format!("Mensagem Live inválida: {e}"), api_key)))?;
                check_provider_error(&data)?;
                if gemini && data.get("setupComplete").is_some() {
                    return Ok(true);
                }
                if !gemini
                    && matches!(
                        data.get("type").and_then(Value::as_str),
                        Some("session.updated" | "transcription_session.updated")
                    )
                {
                    return Ok(true);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_single_session<W, R, S, F>(
    ws_tx: &mut W,
    ws_rx: &mut R,
    pcm_chunks: &mut S,
    pending_buffer: &mut VecDeque<u8>,
    stream_exhausted: &mut bool,
    first_chunk: Vec<u8>,
    start_position: f64,
    profile: &EngineProfile,
    gemini: bool,
    cancel: &CancellationToken,
    config: &LiveSessionConfig,
    started: Instant,
    texts: &mut Vec<String>,
    segments: &mut Vec<Segment>,
    usages: &mut Vec<ApiUsageRecord>,
    on_event: &mut F,
) -> Result<f64, RemoteError>
where
    W: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    S: Stream<Item = Vec<u8>> + Unpin,
    F: FnMut(LiveEvent),
{
    let window_start = start_position;
    let mut sent = start_position;
    let mut turn_start = start_position;
    let mut commit_bounds: VecDeque<(f64, f64)> = VecDeque::new();
    let mut commit_count = 0usize;

    let mut ordered_items: Vec<String> = Vec::new();
    let mut item_bounds: HashMap<String, (f64, f64)> = HashMap::new();
    let mut partial_by_item: HashMap<String, String> = HashMap::new();
    let mut finished_by_item: HashMap<String, String> = HashMap::new();
    let mut emitted_count = 0usize;
    let mut last_gemini_end = start_position;

    let mut next_to_send: Option<Vec<u8>> = Some(first_chunk);
    let mut sender_done = false;
    let mut final_deadline: Option<tokio::time::Instant> = None;
    let socket_closed;

    loop {
        if cancel.is_cancelled() {
            return Ok(sent);
        }

        // Send next PCM chunk inline while we still have chunks in this session window.
        if !sender_done && let Some(raw) = next_to_send.take() {
            let chunk_seconds = raw.len() as f64 / PCM_16K_BYTES_PER_SECOND;
            let frame = if gemini {
                json!({
                    "realtimeInput": {
                        "audio": {
                            "mimeType": "audio/pcm;rate=16000",
                            "data": encode_base64(&raw),
                        }
                    }
                })
            } else {
                let resampled = resample_pcm_16_to_24(&raw);
                json!({
                    "type": "input_audio_buffer.append",
                    "audio": encode_base64(&resampled),
                })
            };
            ws_tx
                .send(Message::Text(frame.to_string().into()))
                .await
                .map_err(|e| RemoteError::WebSocket(e.to_string()))?;
            sent += chunk_seconds;

            if !gemini && sent - turn_start >= config.commit_interval_seconds {
                commit_bounds.push_back((turn_start, sent));
                commit_count += 1;
                let commit_frame = json!({"type": "input_audio_buffer.commit"});
                ws_tx
                    .send(Message::Text(commit_frame.to_string().into()))
                    .await
                    .map_err(|e| RemoteError::WebSocket(e.to_string()))?;
                turn_start = sent;
            }

            if config.pace_realtime && chunk_seconds > 0.0 {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Ok(sent),
                    () = tokio::time::sleep(Duration::from_secs_f64(chunk_seconds)) => {}
                }
            }

            on_event(LiveEvent::Progress {
                processed: sent,
                elapsed: started.elapsed().as_secs_f64(),
            });

            if sent - window_start >= config.session_max_seconds {
                finish_session_sender(
                    ws_tx,
                    gemini,
                    sent,
                    turn_start,
                    &mut commit_bounds,
                    &mut commit_count,
                )
                .await?;
                sender_done = true;
                final_deadline = Some(tokio::time::Instant::now() + config.final_timeout);
            }
        }

        // Pull any ready server messages or wait for next input chunk / ack.
        let recv_step = if !sender_done && next_to_send.is_none() {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(sent),
                msg_opt = ws_rx.next() => RecvStep::Ws(msg_opt),
                chunk_opt = next_pcm_slice(pcm_chunks, pending_buffer, stream_exhausted, cancel) => RecvStep::Chunk(chunk_opt),
            }
        } else {
            let wait_dur = final_deadline
                .map(|d| d.saturating_duration_since(tokio::time::Instant::now()))
                .unwrap_or(config.final_timeout);
            if final_deadline.is_some() && wait_dur.is_zero() {
                return Err(RemoteError::Timeout(
                    "Sessão encerrada sem confirmação final em 60 segundos. Os trechos recebidos foram preservados."
                        .to_string(),
                ));
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(sent),
                res = timeout(wait_dur, ws_rx.next()) => {
                    match res {
                        Ok(msg_opt) => RecvStep::Ws(msg_opt),
                        Err(_) => {
                            if !gemini && sender_done && emitted_count >= commit_count {
                                return Ok(sent);
                            }
                            return Err(RemoteError::Timeout(
                                "Sessão encerrada sem confirmação final em 60 segundos. Os trechos recebidos foram preservados."
                                    .to_string(),
                            ));
                        }
                    }
                }
            }
        };

        match recv_step {
            RecvStep::Chunk(Some(chunk)) => {
                next_to_send = Some(chunk);
            }
            RecvStep::Chunk(None) => {
                if !cancel.is_cancelled() {
                    finish_session_sender(
                        ws_tx,
                        gemini,
                        sent,
                        turn_start,
                        &mut commit_bounds,
                        &mut commit_count,
                    )
                    .await?;
                }
                sender_done = true;
                final_deadline = Some(tokio::time::Instant::now() + config.final_timeout);
                if !gemini && emitted_count >= commit_count {
                    return Ok(sent);
                }
            }
            RecvStep::Ws(Some(Ok(msg))) => {
                let Some(text) = message_as_text(msg) else {
                    continue;
                };
                let data: Value = serde_json::from_str(&text)
                    .map_err(|e| RemoteError::Protocol(format!("Mensagem Live inválida: {e}")))?;
                check_provider_error(&data)?;

                if let Some(raw_usage) = data.get("usageMetadata").or_else(|| data.get("usage"))
                    && let Some(record) =
                        parse_usage_record(raw_usage, &profile.model, profile.protocol)
                {
                    usages.push(record.clone());
                    on_event(LiveEvent::Usage(record));
                }

                if gemini {
                    let content = data.get("serverContent").unwrap_or(&Value::Null);
                    if let Some(interim) = content
                        .get("interimInputTranscription")
                        .and_then(|v| v.get("text"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        on_event(LiveEvent::Partial(interim.to_string()));
                    }

                    let input_text = content
                        .get("inputTranscription")
                        .and_then(|v| v.get("text"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());

                    let emitted_text = if let Some(t) = input_text {
                        Some(t.to_string())
                    } else {
                        extract_model_turn_text(content)
                    };

                    if let Some(t) = emitted_text {
                        let seg = make_approximate_segment(last_gemini_end, sent, t.clone());
                        texts.push(t);
                        segments.push(seg.clone());
                        last_gemini_end = sent;
                        on_event(LiveEvent::Segment(seg));
                        on_event(LiveEvent::Partial(String::new()));
                    }

                    let turn_complete = content
                        .get("turnComplete")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if sender_done && turn_complete {
                        return Ok(sent);
                    }
                } else {
                    let kind = data.get("type").and_then(Value::as_str).unwrap_or("");
                    let item_id = data.get("item_id").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "input_audio_buffer.committed" if !item_id.is_empty() => {
                            let bounds = commit_bounds.pop_front().unwrap_or((turn_start, sent));
                            ordered_items.push(item_id.to_string());
                            item_bounds.insert(item_id.to_string(), bounds);
                        }
                        "conversation.item.input_audio_transcription.delta"
                            if !item_id.is_empty() =>
                        {
                            let delta = data.get("delta").and_then(Value::as_str).unwrap_or("");
                            let entry = partial_by_item.entry(item_id.to_string()).or_default();
                            entry.push_str(delta);
                            on_event(LiveEvent::Partial(entry.clone()));
                        }
                        "conversation.item.input_audio_transcription.completed"
                            if !item_id.is_empty() =>
                        {
                            let transcript = data
                                .get("transcript")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            finished_by_item.insert(item_id.to_string(), transcript);
                        }
                        _ => {}
                    }

                    // Emit completed transcripts strictly in `input_audio_buffer.committed` order.
                    while emitted_count < ordered_items.len() {
                        let current_id = &ordered_items[emitted_count];
                        let Some(transcript) = finished_by_item.remove(current_id) else {
                            break;
                        };
                        let (seg_start, seg_end) = item_bounds
                            .remove(current_id)
                            .unwrap_or((start_position, sent));
                        if !transcript.is_empty() {
                            let seg =
                                make_approximate_segment(seg_start, seg_end, transcript.clone());
                            texts.push(transcript);
                            segments.push(seg.clone());
                            on_event(LiveEvent::Segment(seg));
                        }
                        emitted_count += 1;
                        on_event(LiveEvent::Partial(String::new()));
                    }

                    if sender_done && emitted_count >= commit_count {
                        return Ok(sent);
                    }
                }

                on_event(LiveEvent::Progress {
                    processed: sent,
                    elapsed: started.elapsed().as_secs_f64(),
                });
            }
            RecvStep::Ws(Some(Err(e))) => {
                return Err(RemoteError::WebSocket(e.to_string()));
            }
            RecvStep::Ws(None) => {
                socket_closed = true;
                break;
            }
        }
    }

    if socket_closed && !cancel.is_cancelled() && !sender_done {
        return Err(RemoteError::WebSocket(
            "A conexão Live foi encerrada inesperadamente pelo servidor.".to_string(),
        ));
    }
    Ok(sent)
}

enum RecvStep {
    Ws(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    Chunk(Option<Vec<u8>>),
}

async fn finish_session_sender<W>(
    ws_tx: &mut W,
    gemini: bool,
    sent: f64,
    turn_start: f64,
    commit_bounds: &mut VecDeque<(f64, f64)>,
    commit_count: &mut usize,
) -> Result<(), RemoteError>
where
    W: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    if gemini {
        let frame = json!({"realtimeInput": {"audioStreamEnd": true}});
        ws_tx
            .send(Message::Text(frame.to_string().into()))
            .await
            .map_err(|e| RemoteError::WebSocket(e.to_string()))?;
    } else if sent - turn_start >= OPENAI_MIN_TRAILING_COMMIT_SECONDS {
        commit_bounds.push_back((turn_start, sent));
        *commit_count += 1;
        let frame = json!({"type": "input_audio_buffer.commit"});
        ws_tx
            .send(Message::Text(frame.to_string().into()))
            .await
            .map_err(|e| RemoteError::WebSocket(e.to_string()))?;
    }
    Ok(())
}

async fn next_pcm_slice<S>(
    pcm_chunks: &mut S,
    pending_buffer: &mut VecDeque<u8>,
    stream_exhausted: &mut bool,
    cancel: &CancellationToken,
) -> Option<Vec<u8>>
where
    S: Stream<Item = Vec<u8>> + Unpin,
{
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        if !pending_buffer.is_empty() {
            let take = pending_buffer.len().min(PCM_CHUNK_BYTES);
            return Some(pending_buffer.drain(..take).collect());
        }
        if *stream_exhausted {
            return None;
        }
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return None,
            item = pcm_chunks.next() => item,
        };
        match next {
            Some(bytes) if bytes.is_empty() => continue,
            Some(bytes) => pending_buffer.extend(bytes),
            None => {
                *stream_exhausted = true;
                return None;
            }
        }
    }
}

fn message_as_text(msg: Message) -> Option<String> {
    match msg {
        Message::Text(t) => Some(t.to_string()),
        Message::Binary(b) => String::from_utf8(b.to_vec()).ok(),
        _ => None,
    }
}

fn check_provider_error(data: &Value) -> Result<(), RemoteError> {
    if let Some(err) = data.get("error").filter(|v| !v.is_null()) {
        return Err(RemoteError::WebSocket(
            serde_json::to_string(err)
                .unwrap_or_else(|_| "Erro retornado pelo servidor Live.".to_string()),
        ));
    }
    if let Some(kind) = data.get("type").and_then(Value::as_str)
        && kind.ends_with(".failed")
    {
        return Err(RemoteError::WebSocket(
            serde_json::to_string(data)
                .unwrap_or_else(|_| "Falha retornada pelo servidor Live.".to_string()),
        ));
    }
    Ok(())
}

fn extract_model_turn_text(content: &Value) -> Option<String> {
    let parts = content
        .get("modelTurn")
        .and_then(|mt| mt.get("parts"))
        .and_then(Value::as_array)?;
    let mut text = String::new();
    for part in parts {
        let is_thought = part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_thought && let Some(part_text) = part.get("text").and_then(Value::as_str) {
            text.push_str(part_text);
        }
    }
    if text.is_empty() { None } else { Some(text) }
}
