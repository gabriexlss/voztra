//! Engine profile persistence (schema v2) with v1.5 validation and OS keyring secrets.
//!
//! - Atomic JSON persistence to `engines.json` (`version: 2`).
//! - Automatic v1 -> v2 migration with `<path>.v1.backup`.
//! - Exact v1.5 validation for `baseUrl`, `liveUrl`, `advanced` JSON (<= 64 KB
//!   with forbidden top-level and nested keys), `chunkSeconds` (5..=300),
//!   `temperature` (None or finite >= 0), string fields (<= 16000 chars),
//!   `id != "whisper"`, and active-profile delete guard.
//! - OS keyring integration via [`SecretBackend`] trait and [`KeyringBackend`];
//!   refuses insecure plaintext fallbacks on Linux when `remember = true`, while
//!   allowing in-memory session keys.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;
use uuid::Uuid;
use voztra_protocol::{ApiProtocol, EngineProfile, EngineState, InstructionMode};

use crate::atomic::write_json_pretty_atomic;
use crate::error::{Result, StorageError};

pub const DEFAULT_KEYRING_SERVICE: &str = "voztra";
pub const ENGINES_SCHEMA_VERSION: u32 = 2;
const MAX_STRING_LEN: usize = 16_000;
const MAX_ADVANCED_BYTES: usize = 64_000;
const WHISPER_ENGINE_ID: &str = "whisper";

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

/// Abstract credential vault used by [`ProfileStore`] (real OS keyring or mock in tests).
pub trait SecretBackend: Send + Sync {
    /// Returns `true` only when credentials are stored in an encrypted OS vault.
    fn is_secure(&self) -> bool;

    /// Loads the stored secret for `profile_id`, returning `Ok(None)` if absent.
    fn get_secret(&self, profile_id: &str) -> Result<Option<String>>;

    /// Stores `secret` for `profile_id`.
    fn set_secret(&self, profile_id: &str, secret: &str) -> Result<()>;

    /// Removes any stored secret for `profile_id` (`Ok(())` if already absent).
    fn delete_secret(&self, profile_id: &str) -> Result<()>;
}

/// Real OS keyring backend powered by `keyring` 4.x (Secret Service / Keychain / Credential Manager).
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
    detected_backend: Option<String>,
}

impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new(DEFAULT_KEYRING_SERVICE)
    }
}

impl KeyringBackend {
    pub fn new(service: impl Into<String>) -> Self {
        let detected_backend = std::env::var("KEYRING_BACKEND")
            .ok()
            .or_else(|| std::env::var("VOZTRA_KEYRING_BACKEND").ok());
        Self {
            service: service.into(),
            detected_backend,
        }
    }

    fn is_linux_plaintext_backend(&self) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        self.detected_backend
            .as_deref()
            .is_some_and(is_insecure_backend_name)
    }

    fn entry(&self, profile_id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, profile_id)
            .map_err(|err| StorageError::SecretBackend(err.to_string()))
    }
}

/// Returns `true` if a Linux keyring backend name represents insecure plaintext storage.
pub fn is_insecure_backend_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "basic_text" | "plaintext" | "sample")
}

impl SecretBackend for KeyringBackend {
    fn is_secure(&self) -> bool {
        if self.is_linux_plaintext_backend() {
            return false;
        }
        keyring::Entry::store_status().is_ok()
    }

    fn get_secret(&self, profile_id: &str) -> Result<Option<String>> {
        if self.is_linux_plaintext_backend() {
            return Err(StorageError::InsecureStorage(
                "Plaintext keyring backend rejected on Linux".to_string(),
            ));
        }
        let entry = self.entry(profile_id)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::SecretBackend(format!(
                "Failed to read stored API key for profile '{profile_id}' (please re-enter it): {err}"
            ))),
        }
    }

    fn set_secret(&self, profile_id: &str, secret: &str) -> Result<()> {
        if !self.is_secure() {
            return Err(StorageError::InsecureStorage(
                "OS keyring unavailable or insecure; disable 'Remember key' to use it for this session only.".to_string(),
            ));
        }
        let entry = self.entry(profile_id)?;
        entry
            .set_password(secret)
            .map_err(|err| StorageError::SecretBackend(err.to_string()))
    }

    fn delete_secret(&self, profile_id: &str) -> Result<()> {
        let entry = self.entry(profile_id)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::SecretBackend(err.to_string())),
        }
    }
}

/// In-memory [`SecretBackend`] for isolated unit tests and headless runs.
#[derive(Debug, Default)]
pub struct MemorySecretBackend {
    secure: bool,
    fail_reads: bool,
    entries: Mutex<HashMap<String, String>>,
}

impl MemorySecretBackend {
    pub fn new(secure: bool) -> Self {
        Self {
            secure,
            fail_reads: false,
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_read_failure(mut self, fail_reads: bool) -> Self {
        self.fail_reads = fail_reads;
        self
    }

    pub fn contains(&self, profile_id: &str) -> bool {
        self.entries
            .lock()
            .expect("secret lock poisoned")
            .contains_key(profile_id)
    }
}

impl SecretBackend for MemorySecretBackend {
    fn is_secure(&self) -> bool {
        self.secure
    }

    fn get_secret(&self, profile_id: &str) -> Result<Option<String>> {
        if self.fail_reads {
            return Err(StorageError::SecretBackend(
                "Decrypt error; please re-enter the API key.".to_string(),
            ));
        }
        Ok(self
            .entries
            .lock()
            .expect("secret lock poisoned")
            .get(profile_id)
            .cloned())
    }

    fn set_secret(&self, profile_id: &str, secret: &str) -> Result<()> {
        if !self.secure {
            return Err(StorageError::InsecureStorage(
                "Mock keyring marked insecure".to_string(),
            ));
        }
        self.entries
            .lock()
            .expect("secret lock poisoned")
            .insert(profile_id.to_string(), secret.to_string());
        Ok(())
    }

    fn delete_secret(&self, profile_id: &str) -> Result<()> {
        self.entries
            .lock()
            .expect("secret lock poisoned")
            .remove(profile_id);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRecord {
    profile: EngineProfile,
    #[serde(default)]
    has_stored_key: bool,
    /// Legacy Electron v1.5 `safeStorage` ciphertext (read-only during migration; never echoed back).
    #[serde(default, skip_serializing)]
    encrypted: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnginesFile {
    version: u32,
    #[serde(default = "default_active_id")]
    active_id: String,
    records: Vec<StoredRecord>,
}

fn default_active_id() -> String {
    WHISPER_ENGINE_ID.to_string()
}

struct DraftEntry {
    profile: EngineProfile,
    api_key: String,
}

/// Manages remote engine profiles, drafts, session keys, and OS keyring persistence.
pub struct ProfileStore {
    path: PathBuf,
    secrets: Box<dyn SecretBackend>,
    records: Vec<StoredRecord>,
    drafts: HashMap<String, DraftEntry>,
    session_keys: HashMap<String, String>,
    active_id: String,
}

impl ProfileStore {
    /// Opens `engines.json` using the real OS keyring backend.
    pub fn open_with_keyring(path: impl Into<PathBuf>) -> Result<Self> {
        Self::open(path, Box::new(KeyringBackend::default()))
    }

    /// Opens `engines.json` with a custom [`SecretBackend`].
    /// Migrates schema v1 files cleanly and backs them up to `<path>.v1.backup`.
    pub fn open(path: impl Into<PathBuf>, secrets: Box<dyn SecretBackend>) -> Result<Self> {
        let path = path.into();
        let mut records = Vec::new();
        let mut active_id = WHISPER_ENGINE_ID.to_string();

        if path.exists() {
            let raw = fs::read_to_string(&path)?;
            let parsed: EnginesFile =
                serde_json::from_str(&raw).map_err(|err| StorageError::CorruptData {
                    path: path.clone(),
                    message: format!("Invalid engine profiles file (preserved): {err}"),
                })?;

            if !matches!(parsed.version, 1 | 2) {
                return Err(StorageError::CorruptData {
                    path,
                    message: format!(
                        "Unsupported engine profiles schema version {} (preserved)",
                        parsed.version
                    ),
                });
            }

            if parsed.version == 1 {
                let backup = PathBuf::from(format!("{}.v1.backup", path.display()));
                if !backup.exists() {
                    fs::copy(&path, backup)?;
                }
            }

            records = parsed
                .records
                .into_iter()
                .map(|mut rec| {
                    if rec.profile.instruction_mode.is_none() {
                        rec.profile.instruction_mode =
                            Some(default_instruction_mode(rec.profile.protocol));
                    }
                    // Electron v1.5 `safeStorage` ciphertext cannot be read by Rust keyring;
                    // clear the flag so the user is prompted to re-enter the key.
                    if parsed.version == 1 && rec.encrypted.is_some() {
                        rec.has_stored_key = false;
                    }
                    rec.encrypted = None;
                    rec
                })
                .collect();

            active_id = if parsed.active_id == WHISPER_ENGINE_ID
                || records.iter().any(|r| r.profile.id == parsed.active_id)
            {
                parsed.active_id
            } else {
                WHISPER_ENGINE_ID.to_string()
            };
        }

        Ok(Self {
            path,
            secrets,
            records,
            drafts: HashMap::new(),
            session_keys: HashMap::new(),
            active_id,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn active_id(&self) -> &str {
        &self.active_id
    }

    pub fn secure_storage(&self) -> bool {
        self.secrets.is_secure()
    }

    /// Sets the active engine ID (`"whisper"` or an existing saved/draft profile).
    pub fn set_active(&mut self, id: &str) -> Result<()> {
        if id != WHISPER_ENGINE_ID
            && !self.drafts.contains_key(id)
            && !self.records.iter().any(|r| r.profile.id == id)
        {
            return Err(StorageError::NotFound(format!("Engine profile '{id}'")));
        }
        self.active_id = id.to_string();
        self.persist()
    }

    /// Returns the public secret-free [`EngineState`] snapshot for the UI.
    pub fn snapshot(&self) -> EngineState {
        let mut profiles = Vec::new();
        for rec in &self.records {
            if self.drafts.contains_key(&rec.profile.id) {
                continue;
            }
            let mut profile = rec.profile.clone();
            profile.has_key = Some(
                rec.has_stored_key
                    || self
                        .session_keys
                        .get(&rec.profile.id)
                        .is_some_and(|k| !k.is_empty()),
            );
            profiles.push(profile);
        }
        for draft in self.drafts.values() {
            let mut profile = draft.profile.clone();
            profile.temporary = Some(true);
            profile.has_key = Some(!draft.api_key.is_empty());
            profiles.push(profile);
        }
        EngineState {
            active_id: self.active_id.clone(),
            profiles,
            secure_storage: self.secrets.is_secure(),
        }
    }

    /// Returns a cloned copy of the public profile for `id` (drafts take precedence).
    pub fn get(&self, id: &str) -> Result<EngineProfile> {
        if let Some(draft) = self.drafts.get(id) {
            return Ok(draft.profile.clone());
        }
        self.records
            .iter()
            .find(|r| r.profile.id == id)
            .map(|r| r.profile.clone())
            .ok_or_else(|| StorageError::NotFound(format!("Engine profile '{id}'")))
    }

    /// Returns `(profile, api_key)` for `id`, reading from drafts, session keys, or OS keyring.
    pub fn credentials(&self, id: &str) -> Result<(EngineProfile, String)> {
        if let Some(draft) = self.drafts.get(id) {
            return Ok((draft.profile.clone(), draft.api_key.clone()));
        }
        let rec = self
            .records
            .iter()
            .find(|r| r.profile.id == id)
            .ok_or_else(|| StorageError::NotFound(format!("Engine profile '{id}'")))?;

        if let Some(session_key) = self.session_keys.get(id)
            && !session_key.is_empty()
        {
            return Ok((rec.profile.clone(), session_key.clone()));
        }

        let api_key = if rec.has_stored_key {
            self.secrets.get_secret(id)?.unwrap_or_default()
        } else {
            String::new()
        };

        Ok((rec.profile.clone(), api_key))
    }

    /// Validates and saves a profile (either as an in-memory draft or persisted to disk).
    ///
    /// When `remember = true`, `api_key` is non-empty, and the keyring backend is
    /// insecure or unavailable, returns [`StorageError::InsecureStorage`] and refuses
    /// any plaintext fallback.
    pub fn save(
        &mut self,
        input: EngineProfile,
        api_key: Option<&str>,
        remember: bool,
        temporary: bool,
    ) -> Result<EngineProfile> {
        let mut profile = validate_profile(&input, api_key)?;

        let is_new = profile.id.is_empty();
        if !is_new
            && !self.drafts.contains_key(&profile.id)
            && !self.records.iter().any(|r| r.profile.id == profile.id)
        {
            return Err(StorageError::Validation(format!(
                "Invalid profile identifier: '{}'",
                profile.id
            )));
        }

        if is_new {
            profile.id = Uuid::new_v4().to_string();
        }
        profile.revision = Some(Uuid::new_v4().to_string());
        profile.temporary = None;
        profile.has_key = None;

        if temporary {
            let resolved_key = match api_key {
                Some(k) => k.to_string(),
                None if !is_new => self.credentials(&profile.id)?.1,
                None => String::new(),
            };
            let mut returned = profile.clone();
            returned.temporary = Some(true);
            returned.has_key = Some(!resolved_key.is_empty());
            self.drafts.insert(
                profile.id.clone(),
                DraftEntry {
                    profile,
                    api_key: resolved_key,
                },
            );
            return Ok(returned);
        }

        let effective_key = match api_key {
            Some(k) => Some(k.to_string()),
            None if !is_new => Some(self.credentials(&profile.id)?.1),
            None => None,
        };

        let existing_idx = self.records.iter().position(|r| r.profile.id == profile.id);
        let mut has_stored_key = existing_idx
            .map(|idx| self.records[idx].has_stored_key)
            .unwrap_or(false);

        if let Some(key) = effective_key {
            if remember && !key.is_empty() {
                if !self.secrets.is_secure() {
                    return Err(StorageError::InsecureStorage(
                        "OS keyring unavailable. Uncheck 'Remember key' to use it for this session only.".to_string(),
                    ));
                }
                self.secrets.set_secret(&profile.id, &key)?;
                has_stored_key = true;
                self.session_keys.remove(&profile.id);
            } else {
                if has_stored_key {
                    self.secrets.delete_secret(&profile.id)?;
                    has_stored_key = false;
                }
                if key.is_empty() {
                    self.session_keys.remove(&profile.id);
                } else {
                    self.session_keys.insert(profile.id.clone(), key);
                }
            }
        }

        let mut returned = profile.clone();
        returned.has_key = Some(
            has_stored_key
                || self
                    .session_keys
                    .get(&profile.id)
                    .is_some_and(|k| !k.is_empty()),
        );

        let record = StoredRecord {
            profile,
            has_stored_key,
            encrypted: None,
        };

        match existing_idx {
            Some(idx) => self.records[idx] = record,
            None => self.records.push(record),
        }
        self.drafts.remove(&returned.id);
        self.persist()?;
        Ok(returned)
    }

    /// Discards an unsaved temporary draft profile.
    pub fn discard_draft(&mut self, id: &str) {
        self.drafts.remove(id);
        if self.active_id == id && !self.records.iter().any(|r| r.profile.id == id) {
            self.active_id = WHISPER_ENGINE_ID.to_string();
        }
    }

    /// Deletes a saved profile and removes its stored secret from the OS keyring.
    /// Fails if `id` is currently active.
    pub fn delete(&mut self, id: &str) -> Result<()> {
        if id == self.active_id {
            return Err(StorageError::Validation(
                "Switch to another engine before deleting the active profile.".to_string(),
            ));
        }

        let had_stored = self
            .records
            .iter()
            .find(|r| r.profile.id == id)
            .is_some_and(|r| r.has_stored_key);
        if had_stored {
            self.secrets.delete_secret(id)?;
        }

        self.records.retain(|r| r.profile.id != id);
        self.session_keys.remove(id);
        self.drafts.remove(id);
        self.persist()
    }

    /// Atomically persists schema v2 `engines.json`.
    pub fn persist(&self) -> Result<()> {
        let active_id = if self.records.iter().any(|r| r.profile.id == self.active_id) {
            self.active_id.clone()
        } else {
            WHISPER_ENGINE_ID.to_string()
        };
        let file = EnginesFile {
            version: ENGINES_SCHEMA_VERSION,
            active_id,
            records: self.records.clone(),
        };
        write_json_pretty_atomic(&self.path, &file)
    }
}

/// Returns the v1.5 default [`InstructionMode`] for a given [`ApiProtocol`].
pub const fn default_instruction_mode(protocol: ApiProtocol) -> InstructionMode {
    match protocol {
        ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive => InstructionMode::None,
        _ => InstructionMode::User,
    }
}

/// Validates and normalizes an [`EngineProfile`] against the exact v1.5 security rules.
pub fn validate_profile(profile: &EngineProfile, api_key: Option<&str>) -> Result<EngineProfile> {
    for (field, value) in [
        ("id", profile.id.as_str()),
        ("name", profile.name.as_str()),
        ("baseUrl", profile.base_url.as_str()),
        ("liveUrl", profile.live_url.as_str()),
        ("model", profile.model.as_str()),
        ("instructions", profile.instructions.as_str()),
        ("basePrompt", profile.base_prompt.as_str()),
    ] {
        if value.encode_utf16().count() > MAX_STRING_LEN {
            return Err(StorageError::Validation(format!(
                "Field '{field}' exceeds maximum length of {MAX_STRING_LEN} characters"
            )));
        }
    }

    if profile.id == WHISPER_ENGINE_ID {
        return Err(StorageError::Validation(
            "Profile id cannot be 'whisper'".to_string(),
        ));
    }

    let name = profile.name.trim();
    if name.is_empty() {
        return Err(StorageError::Validation(
            "Profile name is required".to_string(),
        ));
    }

    let normalized_base_url = validate_base_url(&profile.base_url)?;
    if !profile.live_url.is_empty() {
        validate_live_url(&profile.live_url)?;
    }

    validate_advanced(&profile.advanced)?;

    if let Some(temp) = profile.temperature
        && (!temp.is_finite() || temp < 0.0)
    {
        return Err(StorageError::Validation(
            "Temperature must be null or a finite number >= 0".to_string(),
        ));
    }

    if !(5..=300).contains(&profile.chunk_seconds) {
        return Err(StorageError::Validation(
            "chunkSeconds must be between 5 and 300".to_string(),
        ));
    }

    if let Some(key) = api_key
        && key.encode_utf16().count() > MAX_STRING_LEN
    {
        return Err(StorageError::Validation(format!(
            "API key exceeds maximum length of {MAX_STRING_LEN} characters"
        )));
    }

    Ok(EngineProfile {
        id: profile.id.clone(),
        name: name.to_string(),
        provider: profile.provider,
        base_url: normalized_base_url,
        live_url: profile.live_url.clone(),
        protocol: profile.protocol,
        model: profile.model.trim().to_string(),
        instructions: profile.instructions.clone(),
        base_prompt: profile.base_prompt.clone(),
        advanced: profile.advanced.clone(),
        temperature: profile.temperature,
        chunk_seconds: profile.chunk_seconds,
        instruction_mode: Some(
            profile
                .instruction_mode
                .unwrap_or_else(|| default_instruction_mode(profile.protocol)),
        ),
        revision: profile.revision.clone(),
        temporary: profile.temporary,
        has_key: profile.has_key,
    })
}

fn validate_base_url(raw: &str) -> Result<String> {
    let url = Url::parse(raw)
        .map_err(|err| StorageError::Validation(format!("Invalid baseUrl: {err}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(StorageError::Validation(
            "baseUrl must use http or https".to_string(),
        ));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(StorageError::Validation(
            "baseUrl must not contain credentials, query parameters, or fragments".to_string(),
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn validate_live_url(raw: &str) -> Result<()> {
    let url = Url::parse(raw)
        .map_err(|err| StorageError::Validation(format!("Invalid liveUrl: {err}")))?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(StorageError::Validation(
            "liveUrl must use ws or wss".to_string(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(StorageError::Validation(
            "liveUrl must not contain credentials or fragments".to_string(),
        ));
    }
    for (key, _) in url.query_pairs() {
        let lower = key.to_ascii_lowercase();
        if lower.contains("key")
            || lower.contains("token")
            || lower.contains("secret")
            || lower.contains("authorization")
        {
            return Err(StorageError::Validation(format!(
                "liveUrl query parameter '{key}' must not carry credentials; use the API key field"
            )));
        }
    }
    Ok(())
}

fn validate_advanced(advanced: &Map<String, Value>) -> Result<()> {
    let encoded_len = serde_json::to_string(advanced)?.len();
    if encoded_len > MAX_ADVANCED_BYTES {
        return Err(StorageError::Validation(format!(
            "advanced parameters exceed maximum size of {MAX_ADVANCED_BYTES} bytes"
        )));
    }
    check_advanced_map(advanced, true)
}

fn check_advanced_map(map: &Map<String, Value>, top_level: bool) -> Result<()> {
    for (key, value) in map {
        let lower = key.to_ascii_lowercase();
        let forbidden_top = top_level && FORBIDDEN_TOP_LEVEL_KEYS.contains(&lower.as_str());
        let forbidden_nested = FORBIDDEN_NESTED_AUTH_KEYS.contains(&lower.as_str());
        let forbidden_proto = FORBIDDEN_PROTO_KEYS.contains(&key.as_str());
        if forbidden_top || forbidden_nested || forbidden_proto {
            return Err(StorageError::Validation(format!(
                "Forbidden key '{key}' in advanced parameters"
            )));
        }
        check_advanced_value(value)?;
    }
    Ok(())
}

fn check_advanced_value(value: &Value) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::TempDir;
    use voztra_protocol::EngineProvider;

    struct SharedBackend(Arc<MemorySecretBackend>);

    impl SecretBackend for SharedBackend {
        fn is_secure(&self) -> bool {
            self.0.is_secure()
        }
        fn get_secret(&self, profile_id: &str) -> Result<Option<String>> {
            self.0.get_secret(profile_id)
        }
        fn set_secret(&self, profile_id: &str, secret: &str) -> Result<()> {
            self.0.set_secret(profile_id, secret)
        }
        fn delete_secret(&self, profile_id: &str) -> Result<()> {
            self.0.delete_secret(profile_id)
        }
    }

    fn base_profile() -> EngineProfile {
        EngineProfile {
            id: String::new(),
            name: "OpenAI Test".to_string(),
            provider: EngineProvider::Openai,
            base_url: "https://api.openai.com/v1/".to_string(),
            live_url: "wss://api.openai.com/v1/realtime".to_string(),
            protocol: ApiProtocol::OpenaiTranscription,
            model: " gpt-4o-transcribe ".to_string(),
            instructions: String::new(),
            base_prompt: "Transcreva.".to_string(),
            advanced: Map::new(),
            temperature: Some(0.0),
            chunk_seconds: 30,
            instruction_mode: None,
            revision: None,
            temporary: None,
            has_key: None,
        }
    }

    #[test]
    fn saves_persists_secrets_in_keyring_and_never_in_json() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        let mock = Arc::new(MemorySecretBackend::new(true));

        let mut store = ProfileStore::open(&path, Box::new(SharedBackend(mock.clone()))).unwrap();
        let saved = store
            .save(base_profile(), Some("sk-super-secret"), true, false)
            .unwrap();
        assert_eq!(saved.base_url, "https://api.openai.com/v1");
        assert_eq!(saved.model, "gpt-4o-transcribe");
        assert_eq!(saved.instruction_mode, Some(InstructionMode::User));
        assert_eq!(saved.has_key, Some(true));
        assert!(mock.contains(&saved.id));

        let disk = fs::read_to_string(&path).unwrap();
        assert!(!disk.contains("sk-super-secret"));

        store.set_active(&saved.id).unwrap();
        assert!(matches!(
            store.delete(&saved.id),
            Err(StorageError::Validation(_))
        ));

        let reloaded = ProfileStore::open(&path, Box::new(SharedBackend(mock.clone()))).unwrap();
        assert_eq!(reloaded.active_id(), saved.id);
        let (_, key) = reloaded.credentials(&saved.id).unwrap();
        assert_eq!(key, "sk-super-secret");

        // Switch back to whisper and delete
        let mut reloaded = reloaded;
        reloaded.set_active("whisper").unwrap();
        reloaded.delete(&saved.id).unwrap();
        assert!(!mock.contains(&saved.id));
    }

    #[test]
    fn refuses_remember_key_when_keyring_insecure_but_allows_session_key() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        let insecure = Arc::new(MemorySecretBackend::new(false));
        let mut store =
            ProfileStore::open(&path, Box::new(SharedBackend(insecure.clone()))).unwrap();
        assert!(!store.secure_storage());

        let err = store.save(base_profile(), Some("sk-temp"), true, false);
        assert!(matches!(err, Err(StorageError::InsecureStorage(_))));

        // Session-only key works without persisting to disk or keyring
        let saved = store
            .save(base_profile(), Some("sk-session"), false, false)
            .unwrap();
        assert_eq!(saved.has_key, Some(true));
        assert!(!insecure.contains(&saved.id));
        let (_, key) = store.credentials(&saved.id).unwrap();
        assert_eq!(key, "sk-session");
        assert!(!fs::read_to_string(&path).unwrap().contains("sk-session"));
    }

    #[test]
    fn migrates_v1_file_creates_backup_and_defaults_instruction_mode() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        let v1 = serde_json::json!({
            "version": 1,
            "activeId": "dangling-id",
            "records": [{
                "profile": {
                    "id": "gem-1",
                    "name": "Gemini Live",
                    "provider": "gemini",
                    "baseUrl": "https://generativelanguage.googleapis.com/v1beta",
                    "liveUrl": "wss://generativelanguage.googleapis.com/ws",
                    "protocol": "gemini-live",
                    "model": "gemini-2.5",
                    "instructions": "",
                    "basePrompt": "",
                    "advanced": {},
                    "temperature": null,
                    "chunkSeconds": 30
                },
                "encrypted": "legacy-base64-blob"
            }]
        });
        fs::write(&path, serde_json::to_string(&v1).unwrap()).unwrap();

        let store = ProfileStore::open(&path, Box::new(MemorySecretBackend::new(true))).unwrap();
        assert!(dir.path().join("engines.json.v1.backup").exists());
        assert_eq!(store.active_id(), "whisper");

        let p = store.get("gem-1").unwrap();
        assert_eq!(p.instruction_mode, Some(InstructionMode::None));
        let (_, key) = store.credentials("gem-1").unwrap();
        assert!(key.is_empty());
    }

    #[test]
    fn validates_urls_advanced_ranges_and_reserved_id() {
        // whisper id rejected
        let mut p = base_profile();
        p.id = "whisper".to_string();
        assert!(validate_profile(&p, None).is_err());

        // baseUrl credentials/query/fragment/scheme rejected
        for bad in [
            "ftp://example.com",
            "https://user:pass@example.com",
            "https://example.com?api_key=123",
            "https://example.com#frag",
        ] {
            let mut p = base_profile();
            p.base_url = bad.to_string();
            assert!(validate_profile(&p, None).is_err(), "should reject {bad}");
        }

        // liveUrl credentials/secret query params rejected
        for bad in [
            "https://example.com/ws",
            "wss://user@example.com/ws",
            "wss://example.com/ws#hash",
            "wss://example.com/ws?api_key=abc",
            "wss://example.com/ws?accessToken=abc",
            "wss://example.com/ws?secret=abc",
            "wss://example.com/ws?Authorization=abc",
        ] {
            let mut p = base_profile();
            p.live_url = bad.to_string();
            assert!(validate_profile(&p, None).is_err(), "should reject {bad}");
        }

        // chunkSeconds range
        for bad in [4, 301] {
            let mut p = base_profile();
            p.chunk_seconds = bad;
            assert!(validate_profile(&p, None).is_err());
        }

        // temperature
        for bad in [-0.1, f64::NAN, f64::INFINITY] {
            let mut p = base_profile();
            p.temperature = Some(bad);
            assert!(validate_profile(&p, None).is_err());
        }

        // string length > 16000
        let mut p = base_profile();
        p.instructions = "a".repeat(16_001);
        assert!(validate_profile(&p, None).is_err());

        // advanced forbidden top-level and nested keys
        for bad_json in [
            serde_json::json!({ "api_key": "x" }),
            serde_json::json!({ "model": "override" }),
            serde_json::json!({ "stream": true }),
            serde_json::json!({ "nested": { "headers": {} } }),
            serde_json::json!({ "arr": [{ "authorization": "Bearer x" }] }),
            serde_json::json!({ "nested": { "__proto__": {} } }),
            serde_json::json!({ "nested": { "constructor": {} } }),
            serde_json::json!({ "nested": { "prototype": {} } }),
        ] {
            let mut p = base_profile();
            p.advanced = bad_json.as_object().unwrap().clone();
            assert!(
                validate_profile(&p, None).is_err(),
                "should reject {bad_json}"
            );
        }

        // advanced > 64 KB
        let mut p = base_profile();
        p.advanced
            .insert("blob".to_string(), Value::String("x".repeat(65_000)));
        assert!(validate_profile(&p, None).is_err());
    }

    #[test]
    fn corrupt_engines_file_is_preserved() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        fs::write(&path, "{\"version\":99,\"records\":[]}").unwrap();

        let err = ProfileStore::open(&path, Box::new(MemorySecretBackend::new(true)));
        assert!(matches!(err, Err(StorageError::CorruptData { .. })));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"version\":99,\"records\":[]}"
        );
    }

    #[test]
    fn decrypt_error_surfaces_cleanly() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        let mock = Arc::new(MemorySecretBackend::new(true).with_read_failure(true));
        let mut store = ProfileStore::open(&path, Box::new(SharedBackend(mock))).unwrap();
        let saved = store
            .save(base_profile(), Some("sk-123"), true, false)
            .unwrap();

        let err = store.credentials(&saved.id).unwrap_err();
        assert!(matches!(err, StorageError::SecretBackend(_)));
    }

    #[test]
    fn detects_linux_insecure_backend_names() {
        assert!(is_insecure_backend_name("basic_text"));
        assert!(is_insecure_backend_name("Plaintext"));
        assert!(is_insecure_backend_name("sample"));
        assert!(!is_insecure_backend_name("gnome_libsecret"));
        assert!(!is_insecure_backend_name("kwallet6"));
    }

    #[test]
    fn temporary_draft_is_in_memory_only() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("engines.json");
        let mut store =
            ProfileStore::open(&path, Box::new(MemorySecretBackend::new(true))).unwrap();
        let draft = store
            .save(base_profile(), Some("sk-draft"), false, true)
            .unwrap();
        assert_eq!(draft.temporary, Some(true));
        assert_eq!(draft.has_key, Some(true));
        assert!(!path.exists());

        let (_, key) = store.credentials(&draft.id).unwrap();
        assert_eq!(key, "sk-draft");

        store.discard_draft(&draft.id);
        assert!(store.get(&draft.id).is_err());
    }
}
