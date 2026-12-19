//! The four explicit HTTP REST transcription protocols (no paid retries).

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::multipart::{Form, Part};
use serde_json::{Map, Value, json};
use voztra_protocol::{ApiProtocol, ApiUsageRecord, EngineProfile, InstructionMode};

use crate::common::{
    HTTP_ERROR_BODY_PREVIEW_CHARS, RemoteError, build_http_client, compose_instructions,
    effective_instruction_mode, encode_base64, merge_object, parse_response_json,
    parse_usage_record, sanitize_error, truncate_chars, validate_profile,
};

/// Matches Python `urllib.parse.quote(value, safe="")` (RFC 3986 unreserved chars).
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Result of a single HTTP REST transcription request for one WAV chunk.
#[derive(Debug, Clone)]
pub struct HttpTranscription {
    pub text: String,
    pub usage: Option<ApiUsageRecord>,
    pub raw_usage: Option<Value>,
}

/// Extracts transcript text from a `gemini-interactions` response payload.
///
/// Rejects non-`completed` statuses. Accepts `output_text`, `steps/model_output/content`,
/// and falls back to `outputs[]` text parts without leaking input, reasoning, or tool output.
pub fn parse_interaction_text(data: &Value) -> Result<String, RemoteError> {
    if let Some(status) = data
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        && status != "completed"
    {
        return Err(RemoteError::IncompleteInteraction {
            status: status.to_string(),
        });
    }

    if let Some(output_text) = data
        .get("output_text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Ok(output_text.to_string());
    }

    if let Some(steps) = data.get("steps") {
        let mut collected = String::new();
        if let Some(step_list) = steps.as_array() {
            for step in step_list {
                if step.get("type").and_then(Value::as_str) != Some("model_output") {
                    continue;
                }
                if let Some(content) = step.get("content").and_then(Value::as_array) {
                    for part in content {
                        if part.get("type").and_then(Value::as_str) == Some("text")
                            && let Some(text) = part.get("text").and_then(Value::as_str)
                        {
                            collected.push_str(text);
                        }
                    }
                }
            }
        }
        if !collected.is_empty() {
            return Ok(collected);
        }
    }

    let mut fallback = String::new();
    if let Some(outputs) = data.get("outputs").and_then(Value::as_array) {
        for part in outputs {
            if part.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = part.get("text").and_then(Value::as_str)
            {
                fallback.push_str(text);
            }
        }
    }
    Ok(fallback)
}

/// Transcribes a single WAV buffer using one of the four HTTP REST protocols.
///
/// Guarantees:
/// - No paid retries.
/// - Non-2xx responses include at most 1600 chars of sanitized body preview.
/// - HTTP 200 responses with empty transcript text return [`RemoteError::EmptyResponse`].
/// - All errors are sanitized to redact `api_key`.
pub async fn transcribe_wav(
    profile: &EngineProfile,
    api_key: &str,
    wav_bytes: &[u8],
) -> Result<HttpTranscription, RemoteError> {
    let result = transcribe_wav_inner(profile, api_key, wav_bytes).await;
    result.map_err(|err| err.sanitized(api_key))
}

async fn transcribe_wav_inner(
    profile: &EngineProfile,
    api_key: &str,
    wav_bytes: &[u8],
) -> Result<HttpTranscription, RemoteError> {
    validate_profile(profile)?;
    if profile.protocol.is_live() {
        return Err(RemoteError::Validation(
            "Protocolo Live deve ser executado via WebSocket.".to_string(),
        ));
    }

    let client = build_http_client(profile.protocol, api_key)?;
    let base = profile.base_url.trim_end_matches('/');
    let model = profile.model.trim();
    let prompt = compose_instructions(profile);
    let mode = effective_instruction_mode(profile);
    let extra = &profile.advanced;

    let (text, raw_usage) = match profile.protocol {
        ApiProtocol::OpenaiTranscription => {
            send_openai_transcription(
                &client,
                base,
                model,
                &prompt,
                profile.temperature,
                extra,
                wav_bytes,
                api_key,
            )
            .await?
        }
        ApiProtocol::OpenaiChat => {
            send_openai_chat(
                &client,
                base,
                model,
                &prompt,
                mode,
                profile.temperature,
                extra,
                wav_bytes,
                api_key,
            )
            .await?
        }
        ApiProtocol::GeminiContent => {
            send_gemini_content(
                &client,
                base,
                model,
                &prompt,
                mode,
                profile.temperature,
                extra,
                wav_bytes,
                api_key,
            )
            .await?
        }
        ApiProtocol::GeminiInteractions => {
            send_gemini_interactions(
                &client,
                base,
                model,
                &prompt,
                mode,
                profile.temperature,
                extra,
                wav_bytes,
                api_key,
            )
            .await?
        }
        ApiProtocol::OpenaiLive | ApiProtocol::GeminiLive => unreachable!(),
    };

    if text.trim().is_empty() {
        return Err(RemoteError::EmptyResponse(
            "O provedor concluiu sem retornar texto. Confira modelo, áudio e parâmetros."
                .to_string(),
        ));
    }

    let usage = raw_usage
        .as_ref()
        .and_then(|raw| parse_usage_record(raw, model, profile.protocol));

    Ok(HttpTranscription {
        text,
        usage,
        raw_usage,
    })
}

#[allow(clippy::too_many_arguments)]
async fn send_openai_transcription(
    client: &reqwest::Client,
    base: &str,
    model: &str,
    prompt: &str,
    temperature: Option<f64>,
    extra: &Map<String, Value>,
    wav_bytes: &[u8],
    api_key: &str,
) -> Result<(String, Option<Value>), RemoteError> {
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(model.to_string()));
    body.insert(
        "response_format".to_string(),
        Value::String("json".to_string()),
    );
    if !prompt.is_empty() {
        body.insert("prompt".to_string(), Value::String(prompt.to_string()));
    }
    if let Some(temp) = temperature {
        body.insert("temperature".to_string(), json!(temp));
    }
    let merged = merge_object(&body, extra);
    let is_text_format = merged.get("response_format").and_then(Value::as_str) == Some("text");

    let file_part = Part::bytes(wav_bytes.to_vec())
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
    let mut form = Form::new().part("file", file_part);

    for (key, value) in &merged {
        let encoded_value = match value {
            Value::Null => continue,
            Value::Object(_) | Value::Array(_) | Value::Bool(_) => {
                serde_json::to_string(value).map_err(|e| RemoteError::Protocol(e.to_string()))?
            }
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
        };
        form = form.text(key.clone(), encoded_value);
    }

    let url = format!("{base}/audio/transcriptions");
    let response = client
        .post(url)
        .multipart(form)
        .send()
        .await
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;

    if is_text_format {
        let status = response.status();
        let raw_text = response
            .text()
            .await
            .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
        if !status.is_success() {
            return Err(RemoteError::Http {
                status: status.as_u16(),
                body: truncate_chars(
                    &sanitize_error(&raw_text, api_key),
                    HTTP_ERROR_BODY_PREVIEW_CHARS,
                ),
            });
        }
        return Ok((raw_text, None));
    }

    let data = parse_response_json(response, api_key).await?;
    let text = match data.get("text") {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(_) => {
            return Err(RemoteError::Protocol(
                "O provedor retornou conteúdo sem texto de transcrição.".to_string(),
            ));
        }
    };
    let usage = data.get("usage").cloned();
    Ok((text, usage))
}

#[allow(clippy::too_many_arguments)]
async fn send_openai_chat(
    client: &reqwest::Client,
    base: &str,
    model: &str,
    prompt: &str,
    mode: InstructionMode,
    temperature: Option<f64>,
    extra: &Map<String, Value>,
    wav_bytes: &[u8],
    api_key: &str,
) -> Result<(String, Option<Value>), RemoteError> {
    let mut user_content = vec![json!({
        "type": "input_audio",
        "input_audio": {
            "data": encode_base64(wav_bytes),
            "format": "wav",
        }
    })];
    let mut messages = Vec::new();
    if !prompt.is_empty() {
        match mode {
            InstructionMode::System => {
                messages.push(json!({"role": "system", "content": prompt}));
            }
            InstructionMode::User => {
                user_content.insert(0, json!({"type": "text", "text": prompt}));
            }
            InstructionMode::None => {}
        }
    }
    messages.push(json!({"role": "user", "content": user_content}));

    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(model.to_string()));
    body.insert("messages".to_string(), Value::Array(messages));
    body.insert("stream".to_string(), Value::Bool(false));
    if let Some(temp) = temperature {
        body.insert("temperature".to_string(), json!(temp));
    }
    let merged = merge_object(&body, extra);

    let url = format!("{base}/chat/completions");
    let response = client
        .post(url)
        .json(&merged)
        .send()
        .await
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
    let data = parse_response_json(response, api_key).await?;

    let content = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"));
    let text = match content {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(_) => {
            return Err(RemoteError::Protocol(
                "O provedor retornou conteúdo sem texto de transcrição.".to_string(),
            ));
        }
    };
    let usage = data.get("usage").cloned();
    Ok((text, usage))
}

#[allow(clippy::too_many_arguments)]
async fn send_gemini_content(
    client: &reqwest::Client,
    base: &str,
    model: &str,
    prompt: &str,
    mode: InstructionMode,
    temperature: Option<f64>,
    extra: &Map<String, Value>,
    wav_bytes: &[u8],
    api_key: &str,
) -> Result<(String, Option<Value>), RemoteError> {
    let mut parts = vec![json!({
        "inlineData": {
            "mimeType": "audio/wav",
            "data": encode_base64(wav_bytes),
        }
    })];
    let mut body = Map::new();
    if !prompt.is_empty() {
        match mode {
            InstructionMode::System => {
                body.insert(
                    "systemInstruction".to_string(),
                    json!({"parts": [{"text": prompt}]}),
                );
            }
            InstructionMode::User => {
                parts.insert(0, json!({"text": prompt}));
            }
            InstructionMode::None => {}
        }
    }
    body.insert(
        "contents".to_string(),
        json!([{"role": "user", "parts": parts}]),
    );
    if let Some(temp) = temperature {
        body.insert("generationConfig".to_string(), json!({"temperature": temp}));
    }
    let merged = merge_object(&body, extra);

    let stripped = model.strip_prefix("models/").unwrap_or(model);
    let encoded_model = utf8_percent_encode(stripped, PATH_SEGMENT_ENCODE_SET).to_string();
    let url = format!("{base}/models/{encoded_model}:generateContent");
    let response = client
        .post(url)
        .json(&merged)
        .send()
        .await
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
    let data = parse_response_json(response, api_key).await?;

    let mut text = String::new();
    if let Some(candidates) = data.get("candidates").and_then(Value::as_array) {
        for candidate in candidates {
            if let Some(cand_parts) = candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
            {
                for part in cand_parts {
                    let is_thought = part
                        .get("thought")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if !is_thought && let Some(part_text) = part.get("text").and_then(Value::as_str)
                    {
                        text.push_str(part_text);
                    }
                }
            }
        }
    }
    if text.is_empty()
        && let Some(feedback) = data.get("promptFeedback")
    {
        return Err(RemoteError::Protocol(format!(
            "Resposta do provedor: {}",
            serde_json::to_string(feedback).unwrap_or_default()
        )));
    }
    let usage = data.get("usageMetadata").cloned();
    Ok((text, usage))
}

#[allow(clippy::too_many_arguments)]
async fn send_gemini_interactions(
    client: &reqwest::Client,
    base: &str,
    model: &str,
    prompt: &str,
    mode: InstructionMode,
    temperature: Option<f64>,
    extra: &Map<String, Value>,
    wav_bytes: &[u8],
    api_key: &str,
) -> Result<(String, Option<Value>), RemoteError> {
    let stripped = model.strip_prefix("models/").unwrap_or(model);
    let mut input = vec![json!({
        "type": "audio",
        "data": encode_base64(wav_bytes),
        "mime_type": "audio/wav",
    })];
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(stripped.to_string()));
    body.insert("store".to_string(), Value::Bool(false));

    if !prompt.is_empty() {
        match mode {
            InstructionMode::System => {
                body.insert(
                    "system_instruction".to_string(),
                    Value::String(prompt.to_string()),
                );
            }
            InstructionMode::User => {
                input.insert(0, json!({"type": "text", "text": prompt}));
            }
            InstructionMode::None => {
                return Err(RemoteError::Validation(
                    "Escolha como enviar as instruções: sem instruções para Transcribe, texto do usuário ou sistema para modelos compatíveis."
                        .to_string(),
                ));
            }
        }
    }
    body.insert("input".to_string(), Value::Array(input));
    if let Some(temp) = temperature {
        body.insert(
            "generation_config".to_string(),
            json!({"temperature": temp}),
        );
    }
    let merged = merge_object(&body, extra);

    let url = format!("{base}/interactions");
    let response = client
        .post(url)
        .json(&merged)
        .send()
        .await
        .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
    let data = parse_response_json(response, api_key).await?;

    let text = parse_interaction_text(&data)?;
    let usage = data.get("usage").cloned();
    Ok((text, usage))
}
