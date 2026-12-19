//! Validation rules, protocol metadata, provider presets, and key status helpers
//! for the Engines page, matching the Voztra v1.5 spec and `voztra-storage`.

use gpui::private::serde_json::{self, Map, Value};
use voztra_protocol::{ApiProtocol, BASE_PROMPT, EngineProfile, EngineProvider, InstructionMode};

pub const MAX_STRING_LEN: usize = 16_000;
pub const MAX_ADVANCED_BYTES: usize = 64_000;
pub const MIN_CHUNK_SECONDS: u32 = 5;
pub const MAX_CHUNK_SECONDS: u32 = 300;
pub const DEFAULT_CHUNK_SECONDS: u32 = 30;
pub const WHISPER_ENGINE_ID: &str = "whisper";

pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_OPENAI_LIVE_URL: &str = "wss://api.openai.com/v1/realtime";
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const DEFAULT_GEMINI_LIVE_URL: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

const FORBIDDEN_TOP_LEVEL_KEYS: &[&str] = &[
    "api_key",
    "api-key",
    "authorization",
    "headers",
    "file",
    "input",
    "messages",
    "contents",
    "model",
    "setup",
    "url",
    "base_url",
    "base-url",
    "stream",
];

const FORBIDDEN_NESTED_AUTH_KEYS: &[&str] = &["api_key", "api-key", "authorization", "headers"];
const FORBIDDEN_PROTO_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

/// Secret status badge displayed for each connection (never exposes raw API keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    Saved,
    SessionOnly,
    Missing,
}

impl KeyStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Saved => "Chave salva",
            Self::SessionOnly => "Somente sessão",
            Self::Missing => "Sem chave",
        }
    }
}

/// Computes the secret status badge without ever reading or displaying raw secrets.
pub fn key_status(profile: &EngineProfile, session_only: bool) -> KeyStatus {
    if session_only {
        return KeyStatus::SessionOnly;
    }
    match (profile.has_key, profile.temporary.unwrap_or(false)) {
        (Some(true), true) => KeyStatus::SessionOnly,
        (Some(true), false) => KeyStatus::Saved,
        _ => KeyStatus::Missing,
    }
}

/// Returns the stable kebab-case identifier for an [`ApiProtocol`].
pub const fn protocol_slug(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::OpenaiTranscription => "openai-transcription",
        ApiProtocol::OpenaiChat => "openai-chat",
        ApiProtocol::GeminiContent => "gemini-content",
        ApiProtocol::GeminiInteractions => "gemini-interactions",
        ApiProtocol::OpenaiLive => "openai-live",
        ApiProtocol::GeminiLive => "gemini-live",
    }
}

/// Short Portuguese description of the payload format for each protocol.
pub const fn protocol_description(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::OpenaiTranscription => {
            "Multipart POST /audio/transcriptions (whisper-1, gpt-4o-transcribe)."
        }
        ApiProtocol::OpenaiChat => {
            "POST /chat/completions com input_audio em base64 (WAV)."
        }
        ApiProtocol::GeminiContent => {
            "POST /models/{modelo}:generateContent com inlineData (WAV base64)."
        }
        ApiProtocol::GeminiInteractions => {
            "POST /interactions para modelos Gemini compatíveis com Interactions."
        }
        ApiProtocol::OpenaiLive => {
            "Streaming WebSocket em tempo real via OpenAI Realtime API."
        }
        ApiProtocol::GeminiLive => {
            "Streaming WebSocket bidirecional via Gemini Live API."
        }
    }
}

/// Authoritative v1.5 default [`InstructionMode`] for a protocol.
pub const fn default_instruction_mode(protocol: ApiProtocol) -> InstructionMode {
    match protocol {
        ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive => InstructionMode::None,
        _ => InstructionMode::User,
    }
}

/// Short display label for an [`EngineProvider`].
pub const fn provider_label(provider: EngineProvider) -> &'static str {
    match provider {
        EngineProvider::Openai => "OpenAI",
        EngineProvider::Gemini => "Gemini",
        EngineProvider::Custom => "Custom",
    }
}

/// Short label for an [`InstructionMode`].
pub const fn instruction_mode_label(mode: InstructionMode) -> &'static str {
    match mode {
        InstructionMode::User => "user",
        InstructionMode::System => "system",
        InstructionMode::None => "none",
    }
}

/// Short Portuguese description for an [`InstructionMode`].
pub const fn instruction_mode_description(mode: InstructionMode) -> &'static str {
    match mode {
        InstructionMode::User => "Envia as instruções junto ao conteúdo de áudio do usuário.",
        InstructionMode::System => "Envia as instruções no campo de sistema do provedor.",
        InstructionMode::None => "Não envia instruções extras (padrão Gemini Interactions/Live).",
    }
}

/// Preset defaults applied when selecting a provider for a new connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    pub provider: EngineProvider,
    pub name: &'static str,
    pub base_url: &'static str,
    pub live_url: &'static str,
    pub protocol: ApiProtocol,
    pub model: &'static str,
    pub instruction_mode: InstructionMode,
}

pub fn provider_preset(provider: EngineProvider) -> ProviderPreset {
    match provider {
        EngineProvider::Openai => ProviderPreset {
            provider: EngineProvider::Openai,
            name: "OpenAI API",
            base_url: DEFAULT_OPENAI_BASE_URL,
            live_url: DEFAULT_OPENAI_LIVE_URL,
            protocol: ApiProtocol::OpenaiTranscription,
            model: "whisper-1",
            instruction_mode: default_instruction_mode(ApiProtocol::OpenaiTranscription),
        },
        EngineProvider::Gemini => ProviderPreset {
            provider: EngineProvider::Gemini,
            name: "Google Gemini",
            base_url: DEFAULT_GEMINI_BASE_URL,
            live_url: DEFAULT_GEMINI_LIVE_URL,
            protocol: ApiProtocol::GeminiContent,
            model: "gemini-2.5-flash",
            instruction_mode: default_instruction_mode(ApiProtocol::GeminiContent),
        },
        EngineProvider::Custom => ProviderPreset {
            provider: EngineProvider::Custom,
            name: "API personalizada",
            base_url: "",
            live_url: "",
            protocol: ApiProtocol::OpenaiTranscription,
            model: "",
            instruction_mode: default_instruction_mode(ApiProtocol::OpenaiTranscription),
        },
    }
}

/// Default live WebSocket URL hint for Live protocols when the field is empty.
pub const fn default_live_url_for(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::OpenaiLive => DEFAULT_OPENAI_LIVE_URL,
        ApiProtocol::GeminiLive => DEFAULT_GEMINI_LIVE_URL,
        _ => "",
    }
}

/// Builds a fresh unsaved [`EngineProfile`] draft initialized from `provider`.
pub fn new_draft_profile(provider: EngineProvider) -> EngineProfile {
    let preset = provider_preset(provider);
    EngineProfile {
        id: String::new(),
        name: preset.name.to_string(),
        provider: preset.provider,
        base_url: preset.base_url.to_string(),
        live_url: String::new(),
        protocol: preset.protocol,
        model: preset.model.to_string(),
        instructions: String::new(),
        base_prompt: BASE_PROMPT.to_string(),
        advanced: Map::new(),
        temperature: None,
        chunk_seconds: DEFAULT_CHUNK_SECONDS,
        instruction_mode: Some(preset.instruction_mode),
        revision: None,
        temporary: Some(true),
        has_key: Some(false),
    }
}

/// Formats an `advanced` JSON map as pretty indented JSON for editing.
pub fn format_advanced_json(advanced: &Map<String, Value>) -> String {
    if advanced.is_empty() {
        "{}".to_string()
    } else {
        serde_json::to_string_pretty(&Value::Object(advanced.clone()))
            .unwrap_or_else(|_| "{}".to_string())
    }
}

/// Raw string values collected from the editor inputs prior to validation.
#[derive(Debug, Clone)]
pub struct EditorFormInput {
    pub id: String,
    pub name: String,
    pub provider: EngineProvider,
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub live_url: String,
    pub api_key: String,
    pub model: String,
    pub chunk_seconds: String,
    pub temperature: String,
    pub instruction_mode: InstructionMode,
    pub base_prompt: String,
    pub instructions: String,
    pub advanced_json: String,
    pub revision: Option<String>,
    pub temporary: Option<bool>,
    pub has_key: Option<bool>,
}

/// Per-field validation messages produced when validating the editor form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldErrors {
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub live_url: Option<String>,
    pub api_key: Option<String>,
    pub chunk_seconds: Option<String>,
    pub temperature: Option<String>,
    pub advanced: Option<String>,
    pub general: Option<String>,
}

impl FieldErrors {
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.base_url.is_none()
            && self.live_url.is_none()
            && self.api_key.is_none()
            && self.chunk_seconds.is_none()
            && self.temperature.is_none()
            && self.advanced.is_none()
            && self.general.is_none()
    }
}

/// Validates and normalizes `raw` as an `http:`/`https:` base URL without credentials, query, or hash.
pub fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Informe a URL base (http:// ou https://).".to_string());
    }
    if trimmed.encode_utf16().count() > MAX_STRING_LEN {
        return Err(format!(
            "A URL base excede o limite de {MAX_STRING_LEN} caracteres."
        ));
    }

    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "A URL base deve começar com http:// ou https://.".to_string())?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "http" && scheme_lower != "https" {
        return Err("A URL base deve usar http:// ou https://.".to_string());
    }
    if rest.is_empty() || rest.starts_with('/') {
        return Err("A URL base precisa informar um host válido.".to_string());
    }
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.contains('@') {
        return Err("A URL base não pode conter usuário ou senha.".to_string());
    }
    if rest.contains('?') {
        return Err("A URL base não pode conter query string (?...).".to_string());
    }
    if rest.contains('#') {
        return Err("A URL base não pode conter fragmento (#...).".to_string());
    }
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return Err("A URL base contém um host inválido.".to_string());
    }

    Ok(trimmed.trim_end_matches('/').to_string())
}

/// Validates `raw` as a `ws:`/`wss:` live URL without credentials, hash, or auth query params.
pub fn validate_live_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.encode_utf16().count() > MAX_STRING_LEN {
        return Err(format!(
            "A URL WebSocket excede o limite de {MAX_STRING_LEN} caracteres."
        ));
    }

    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "A URL WebSocket deve começar com ws:// ou wss://.".to_string())?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "ws" && scheme_lower != "wss" {
        return Err("A URL WebSocket deve usar ws:// ou wss://.".to_string());
    }
    if rest.is_empty() || rest.starts_with('/') {
        return Err("A URL WebSocket precisa informar um host válido.".to_string());
    }
    let before_query = rest.split('?').next().unwrap_or(rest);
    let authority = before_query.split('/').next().unwrap_or(before_query);
    if authority.contains('@') {
        return Err("A URL WebSocket não pode conter usuário ou senha.".to_string());
    }
    if rest.contains('#') {
        return Err("A URL WebSocket não pode conter fragmento (#...).".to_string());
    }
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return Err("A URL WebSocket contém um host inválido.".to_string());
    }
    if let Some((_, query)) = rest.split_once('?') {
        for pair in query.split('&') {
            let key = pair.split('=').next().unwrap_or(pair);
            let lower = key.to_ascii_lowercase();
            if lower.contains("key")
                || lower.contains("token")
                || lower.contains("secret")
                || lower.contains("authorization")
            {
                return Err(format!(
                    "O parâmetro '{key}' na URL WebSocket não pode carregar credenciais; use o campo Chave de API."
                ));
            }
        }
    }

    Ok(trimmed.to_string())
}

/// Validates chunk duration (`5..=300` integer seconds).
pub fn validate_chunk_seconds(raw: &str) -> Result<u32, String> {
    let trimmed = raw.trim();
    let parsed: u32 = trimmed
        .parse()
        .map_err(|_| format!("Informe um número inteiro entre {MIN_CHUNK_SECONDS} e {MAX_CHUNK_SECONDS} s."))?;
    if !(MIN_CHUNK_SECONDS..=MAX_CHUNK_SECONDS).contains(&parsed) {
        return Err(format!(
            "A duração do bloco deve ficar entre {MIN_CHUNK_SECONDS} e {MAX_CHUNK_SECONDS} segundos."
        ));
    }
    Ok(parsed)
}

/// Validates optional temperature (`None` if blank, else finite float `>= 0`).
pub fn validate_temperature(raw: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let normalized = trimmed.replace(',', ".");
    let parsed: f64 = normalized
        .parse()
        .map_err(|_| "A temperatura deve ser um número decimal >= 0 (ou vazia).".to_string())?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err("A temperatura deve ser finita e >= 0.".to_string());
    }
    Ok(Some(parsed))
}

/// Parses and validates the advanced JSON parameters object against v1.5 security rules.
pub fn parse_and_validate_advanced_json(raw: &str) -> Result<Map<String, Value>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    if trimmed.len() > MAX_ADVANCED_BYTES {
        return Err(format!(
            "Parâmetros avançados excedem o limite de {MAX_ADVANCED_BYTES} bytes."
        ));
    }

    let value: Value =
        serde_json::from_str(trimmed).map_err(|err| format!("JSON inválido: {err}"))?;
    let map = match value {
        Value::Object(map) => map,
        _ => {
            return Err("Os parâmetros avançados devem ser um objeto JSON ({ ... }).".to_string());
        }
    };

    let encoded_len = serde_json::to_string(&map)
        .map_err(|err| format!("Erro ao serializar JSON: {err}"))?
        .len();
    if encoded_len > MAX_ADVANCED_BYTES {
        return Err(format!(
            "Parâmetros avançados excedem o limite de {MAX_ADVANCED_BYTES} bytes."
        ));
    }

    check_advanced_map(&map, true)?;
    Ok(map)
}

fn check_advanced_map(map: &Map<String, Value>, top_level: bool) -> Result<(), String> {
    for (key, value) in map {
        let lower = key.to_ascii_lowercase();
        let forbidden_top = top_level && FORBIDDEN_TOP_LEVEL_KEYS.contains(&lower.as_str());
        let forbidden_nested = FORBIDDEN_NESTED_AUTH_KEYS.contains(&lower.as_str());
        let forbidden_proto = FORBIDDEN_PROTO_KEYS.contains(&key.as_str());
        if forbidden_top || forbidden_nested || forbidden_proto {
            return Err(format!(
                "Chave bloqueada por segurança nos parâmetros avançados: '{key}'."
            ));
        }
        check_advanced_value(value)?;
    }
    Ok(())
}

fn check_advanced_value(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(map) => check_advanced_map(map, false),
        Value::Array(items) => {
            for item in items {
                check_advanced_value(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Validates the full editor form and returns `(EngineProfile, optional_trimmed_key)`.
pub fn validate_editor_form(
    input: &EditorFormInput,
    remember_key: bool,
    secure_storage: bool,
) -> Result<(EngineProfile, Option<String>), FieldErrors> {
    let mut errors = FieldErrors::default();

    if input.id == WHISPER_ENGINE_ID {
        errors.general = Some("O identificador 'whisper' é reservado para o motor local.".to_string());
    }

    let name = input.name.trim();
    if name.is_empty() {
        errors.name = Some("Informe um nome para a conexão.".to_string());
    } else if name.encode_utf16().count() > MAX_STRING_LEN {
        errors.name = Some(format!("O nome excede {MAX_STRING_LEN} caracteres."));
    }

    let base_url = match validate_base_url(&input.base_url) {
        Ok(url) => url,
        Err(err) => {
            errors.base_url = Some(err);
            String::new()
        }
    };

    let live_url = if input.protocol.is_live() || !input.live_url.trim().is_empty() {
        match validate_live_url(&input.live_url) {
            Ok(url) => url,
            Err(err) => {
                errors.live_url = Some(err);
                String::new()
            }
        }
    } else {
        String::new()
    };

    let model = input.model.trim();
    if model.encode_utf16().count() > MAX_STRING_LEN {
        errors.general = Some(format!("O modelo excede {MAX_STRING_LEN} caracteres."));
    }
    if input.base_prompt.encode_utf16().count() > MAX_STRING_LEN {
        errors.general = Some(format!("O prompt base excede {MAX_STRING_LEN} caracteres."));
    }
    if input.instructions.encode_utf16().count() > MAX_STRING_LEN {
        errors.general = Some(format!("As instruções excedem {MAX_STRING_LEN} caracteres."));
    }

    let chunk_seconds = match validate_chunk_seconds(&input.chunk_seconds) {
        Ok(secs) => secs,
        Err(err) => {
            errors.chunk_seconds = Some(err);
            DEFAULT_CHUNK_SECONDS
        }
    };

    let temperature = match validate_temperature(&input.temperature) {
        Ok(temp) => temp,
        Err(err) => {
            errors.temperature = Some(err);
            None
        }
    };

    let advanced = match parse_and_validate_advanced_json(&input.advanced_json) {
        Ok(map) => map,
        Err(err) => {
            errors.advanced = Some(err);
            Map::new()
        }
    };

    let api_key = {
        let trimmed = input.api_key.trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.encode_utf16().count() > MAX_STRING_LEN {
            errors.api_key = Some(format!("A chave excede {MAX_STRING_LEN} caracteres."));
            None
        } else {
            Some(trimmed.to_string())
        }
    };

    if remember_key && !secure_storage && api_key.is_some() {
        errors.api_key = Some(
            "Cofre seguro do SO indisponível; desmarque 'Lembrar chave' para usar apenas nesta sessão."
                .to_string(),
        );
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let profile = EngineProfile {
        id: input.id.clone(),
        name: name.to_string(),
        provider: input.provider,
        base_url,
        live_url,
        protocol: input.protocol,
        model: model.to_string(),
        instructions: input.instructions.clone(),
        base_prompt: input.base_prompt.clone(),
        advanced,
        temperature,
        chunk_seconds,
        instruction_mode: Some(input.instruction_mode),
        revision: input.revision.clone(),
        temporary: input.temporary,
        has_key: input.has_key,
    };

    Ok((profile, api_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_input() -> EditorFormInput {
        EditorFormInput {
            id: "openai-1".to_string(),
            name: "OpenAI Prod".to_string(),
            provider: EngineProvider::Openai,
            protocol: ApiProtocol::OpenaiTranscription,
            base_url: "https://api.openai.com/v1/".to_string(),
            live_url: String::new(),
            api_key: "sk-test-123".to_string(),
            model: "whisper-1".to_string(),
            chunk_seconds: "30".to_string(),
            temperature: String::new(),
            instruction_mode: InstructionMode::User,
            base_prompt: BASE_PROMPT.to_string(),
            instructions: String::new(),
            advanced_json: "{}".to_string(),
            revision: None,
            temporary: Some(false),
            has_key: Some(false),
        }
    }

    #[test]
    fn default_instruction_mode_matches_v15_spec() {
        assert_eq!(
            default_instruction_mode(ApiProtocol::OpenaiTranscription),
            InstructionMode::User
        );
        assert_eq!(
            default_instruction_mode(ApiProtocol::OpenaiChat),
            InstructionMode::User
        );
        assert_eq!(
            default_instruction_mode(ApiProtocol::GeminiContent),
            InstructionMode::User
        );
        assert_eq!(
            default_instruction_mode(ApiProtocol::OpenaiLive),
            InstructionMode::User
        );
        assert_eq!(
            default_instruction_mode(ApiProtocol::GeminiInteractions),
            InstructionMode::None
        );
        assert_eq!(
            default_instruction_mode(ApiProtocol::GeminiLive),
            InstructionMode::None
        );
    }

    #[test]
    fn all_six_protocols_have_distinct_slugs_and_descriptions() {
        let mut slugs = Vec::new();
        for p in ApiProtocol::ALL {
            let slug = protocol_slug(p);
            assert!(!slugs.contains(&slug));
            assert!(!protocol_description(p).is_empty());
            slugs.push(slug);
        }
        assert_eq!(slugs.len(), 6);
    }

    #[test]
    fn base_url_validation_matches_v15_rules() {
        assert_eq!(
            validate_base_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert!(validate_base_url("http://localhost:8080/v1").is_ok());
        assert!(validate_base_url("").is_err());
        assert!(validate_base_url("ftp://example.com").is_err());
        assert!(validate_base_url("https://user:pass@example.com").is_err());
        assert!(validate_base_url("https://example.com/v1?foo=bar").is_err());
        assert!(validate_base_url("https://example.com/v1#frag").is_err());
    }

    #[test]
    fn live_url_validation_rejects_secret_query_params() {
        assert!(validate_live_url("").is_ok());
        assert!(validate_live_url("wss://api.openai.com/v1/realtime?model=gpt-4o").is_ok());
        assert!(validate_live_url("https://api.openai.com/v1").is_err());
        assert!(validate_live_url("wss://user@example.com/ws").is_err());
        assert!(validate_live_url("wss://example.com/ws#hash").is_err());
        assert!(validate_live_url("wss://example.com/ws?api_key=abc").is_err());
        assert!(validate_live_url("wss://example.com/ws?token=abc").is_err());
        assert!(validate_live_url("wss://example.com/ws?secret=abc").is_err());
        assert!(validate_live_url("wss://example.com/ws?authorization=abc").is_err());
    }

    #[test]
    fn chunk_seconds_and_temperature_validation() {
        assert_eq!(validate_chunk_seconds("5").unwrap(), 5);
        assert_eq!(validate_chunk_seconds("300").unwrap(), 300);
        assert!(validate_chunk_seconds("4").is_err());
        assert!(validate_chunk_seconds("301").is_err());
        assert!(validate_chunk_seconds("abc").is_err());

        assert_eq!(validate_temperature("").unwrap(), None);
        assert_eq!(validate_temperature("0").unwrap(), Some(0.0));
        assert_eq!(validate_temperature("0.25").unwrap(), Some(0.25));
        assert_eq!(validate_temperature("0,5").unwrap(), Some(0.5));
        assert!(validate_temperature("-0.1").is_err());
        assert!(validate_temperature("NaN").is_err());
        assert!(validate_temperature("inf").is_err());
    }

    #[test]
    fn advanced_json_rejects_forbidden_keys_and_non_objects() {
        assert!(parse_and_validate_advanced_json("").unwrap().is_empty());
        assert!(parse_and_validate_advanced_json(r#"{"language":"pt"}"#).is_ok());
        assert!(parse_and_validate_advanced_json("[1,2,3]").is_err());
        assert!(parse_and_validate_advanced_json(r#""hello""#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"api_key":"x"}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"Authorization":"Bearer x"}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"headers":{}}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"model":"gpt"}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"stream":true}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"nested":{"api-key":"x"}}"#).is_err());
        assert!(parse_and_validate_advanced_json(r#"{"nested":{"__proto__":{}}}"#).is_err());
    }

    #[test]
    fn validate_editor_form_blocks_remember_without_secure_storage() {
        let input = valid_input();
        assert!(validate_editor_form(&input, true, true).is_ok());
        let err = validate_editor_form(&input, true, false).unwrap_err();
        assert!(err.api_key.is_some());
        // Session-only is explicitly allowed when !secure_storage.
        assert!(validate_editor_form(&input, false, false).is_ok());
    }

    #[test]
    fn key_status_never_leaks_secrets() {
        let mut p = new_draft_profile(EngineProvider::Openai);
        assert_eq!(key_status(&p, false), KeyStatus::Missing);
        assert_eq!(key_status(&p, true), KeyStatus::SessionOnly);
        p.has_key = Some(true);
        p.temporary = Some(true);
        assert_eq!(key_status(&p, false), KeyStatus::SessionOnly);
        p.temporary = Some(false);
        assert_eq!(key_status(&p, false), KeyStatus::Saved);
    }
}
