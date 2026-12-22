//! Non-blocking async Tauri v2 commands and WebView event bridge for Voztra 2.0.
//!
//! Every command runs asynchronously on Tokio (`spawn_blocking` for sync I/O or SQLite)
//! so the GTK/WebView2 UI thread never blocks on worker RPCs, model loads, or dialogs.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{Notify, OnceCell};
use tracing::{error, warn};
use voztra_audio::{AUDIO_EXTENSIONS, MEDIA_EXTENSIONS, VIDEO_EXTENSIONS};
use voztra_core::{BackendEvent, RenameKind, VoztraCore};
use voztra_protocol::{
    AudioFile, EngineProfile, EngineTest, Job, ModelAction, ModelId, ModelQuantization, Options,
    RemoteModel, Segment, Snapshot, UpdateCommand, UpdateState,
};
use voztra_storage::{AppSettings, ExportFormat};

/// Tauri event name carrying normalized live backend events.
pub const EVENT_CORE: &str = "core:event";
/// Tauri event name carrying updater state transitions.
pub const EVENT_UPDATE: &str = "core:update";
/// Tauri event name carrying interactive confirmation prompts.
pub const EVENT_CONFIRMATION: &str = "core:confirmation";

/// Managed async container holding the booted [`VoztraCore`] instance.
///
/// Allows `tauri::Builder::setup` to spawn `VoztraCore::boot` in the background without
/// blocking the main window thread while commands gracefully await readiness.
#[derive(Clone, Default)]
pub struct CoreState {
    inner: Arc<CoreStateInner>,
}

#[derive(Default)]
struct CoreStateInner {
    core: OnceCell<VoztraCore>,
    error: StdMutex<Option<String>>,
    failed: AtomicBool,
    shut_down: AtomicBool,
    ready: Notify,
}

impl CoreState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_core(&self, core: VoztraCore) {
        let _ = self.inner.core.set(core);
        self.inner.ready.notify_waiters();
    }

    pub fn set_error(&self, message: String) {
        *self.inner.error.lock().expect("core error lock poisoned") = Some(message);
        self.inner.failed.store(true, Ordering::SeqCst);
        self.inner.ready.notify_waiters();
    }

    /// Returns the booted [`VoztraCore`], awaiting initial async boot if still starting.
    pub async fn get(&self) -> Result<VoztraCore, String> {
        loop {
            if let Some(core) = self.inner.core.get() {
                return Ok(core.clone());
            }
            if self.inner.failed.load(Ordering::SeqCst) {
                let err = self
                    .inner
                    .error
                    .lock()
                    .expect("core error lock poisoned")
                    .clone()
                    .unwrap_or_else(|| "Voztra backend failed to start.".to_string());
                return Err(err);
            }
            let notified = self.inner.ready.notified();
            if let Some(core) = self.inner.core.get() {
                return Ok(core.clone());
            }
            if self.inner.failed.load(Ordering::SeqCst) {
                continue;
            }
            notified.await;
        }
    }

    /// Returns the booted core if already initialized without waiting.
    pub fn try_get(&self) -> Option<VoztraCore> {
        self.inner.core.get().cloned()
    }

    /// Marks shutdown as begun and returns `true` only on the first call.
    pub fn begin_shutdown(&self) -> bool {
        !self.inner.shut_down.swap(true, Ordering::SeqCst)
    }
}

/// Serializable microphone device metadata matching the frozen JS contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Locale catalog metadata matching the frozen JS contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct I18nLocaleItem {
    pub code: String,
    pub name: String,
    pub custom: bool,
}

/// Full translation payload returned by `i18n_snapshot` and `set_locale`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct I18nPayload {
    pub locale: String,
    pub locales: Vec<I18nLocaleItem>,
    pub strings: HashMap<String, String>,
    pub locales_dir: String,
}

fn build_i18n_payload(
    locale: String,
    locales: Vec<voztra_i18n::LocaleInfo>,
    strings: HashMap<String, String>,
    locales_dir: PathBuf,
) -> I18nPayload {
    I18nPayload {
        locale,
        locales: locales
            .into_iter()
            .map(|item| I18nLocaleItem {
                code: item.code,
                name: item.name,
                custom: item.external,
            })
            .collect(),
        strings,
        locales_dir: locales_dir.to_string_lossy().into_owned(),
    }
}

fn err_str(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Validates that an external reference URL strictly uses `http://` or `https://`.
pub fn validate_reference_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Reference URL cannot be empty.".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Reference URL contains invalid control characters.".to_string());
    }
    let parsed = tauri::Url::parse(trimmed).map_err(|err| format!("Invalid URL: {err}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        scheme => Err(format!(
            "Blocked unsupported URL scheme '{scheme}'; only http:// and https:// are allowed."
        )),
    }
}

/// Converts a [`BackendEvent`] into the normalized `(channel, payload)` emitted to the WebView.
pub fn backend_event_to_wire(event: BackendEvent) -> Option<(&'static str, Value)> {
    match event {
        BackendEvent::Snapshot(snapshot) => Some((
            EVENT_CORE,
            json!({
                "type": "state",
                "snapshot": snapshot,
            }),
        )),
        BackendEvent::Metrics(metrics) => Some((
            EVENT_CORE,
            json!({
                "type": "metrics",
                "cpu": metrics.cpu,
                "appCpu": metrics.app_cpu,
                "ram": metrics.ram,
                "totalRam": metrics.total_ram,
                "appRam": metrics.app_ram,
                "coreRam": metrics.core_ram,
                "memoryKind": metrics.memory_kind,
                "gpus": metrics.gpus,
            }),
        )),
        BackendEvent::Stage { job_id, message } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("stage"));
            if let Some(id) = job_id {
                obj.insert("jobId".into(), json!(id));
            }
            obj.insert("message".into(), json!(message));
            Some((EVENT_CORE, Value::Object(obj)))
        }
        BackendEvent::Segment { job_id, segment } => Some((
            EVENT_CORE,
            json!({
                "type": "segment",
                "jobId": job_id,
                "segment": segment,
            }),
        )),
        BackendEvent::Progress {
            job_id,
            percent,
            processed,
            duration,
            elapsed,
            speed,
            eta,
        } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("progress"));
            obj.insert("jobId".into(), json!(job_id));
            if let Some(v) = percent {
                obj.insert("percent".into(), json!(v));
            }
            if let Some(v) = processed {
                obj.insert("processed".into(), json!(v));
            }
            if let Some(v) = duration {
                obj.insert("duration".into(), json!(v));
            }
            if let Some(v) = elapsed {
                obj.insert("elapsed".into(), json!(v));
            }
            if let Some(v) = speed {
                obj.insert("speed".into(), json!(v));
            }
            if let Some(v) = eta {
                obj.insert("eta".into(), json!(v));
            }
            Some((EVENT_CORE, Value::Object(obj)))
        }
        BackendEvent::Download {
            model,
            quantization,
            percent,
            message,
        } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("download"));
            obj.insert("model".into(), json!(model));
            if let Some(q) = quantization {
                obj.insert("quantization".into(), json!(q));
            }
            obj.insert("percent".into(), json!(percent));
            obj.insert("message".into(), json!(message));
            Some((EVENT_CORE, Value::Object(obj)))
        }
        BackendEvent::JobComplete {
            job_id,
            segments,
            usage,
            elapsed,
            duration,
        } => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("complete"));
            obj.insert("jobId".into(), json!(job_id));
            obj.insert("segments".into(), json!(segments));
            if let Some(u) = usage {
                obj.insert("usage".into(), json!(u));
            }
            if let Some(e) = elapsed {
                obj.insert("elapsed".into(), json!(e));
            }
            if let Some(d) = duration {
                obj.insert("duration".into(), json!(d));
            }
            Some((EVENT_CORE, Value::Object(obj)))
        }
        BackendEvent::JobCancelled { job_id } => Some((
            EVENT_CORE,
            json!({
                "type": "cancelled",
                "jobId": job_id,
            }),
        )),
        BackendEvent::Error { job_id, message } => match job_id {
            Some(id) => Some((
                EVENT_CORE,
                json!({
                    "type": "error",
                    "jobId": id,
                    "message": message,
                }),
            )),
            None => Some((
                EVENT_CORE,
                json!({
                    "type": "fatal",
                    "message": message,
                }),
            )),
        },
        BackendEvent::Notification { level, message } => {
            if level == "restarting" {
                Some((
                    EVENT_CORE,
                    json!({
                        "type": "restarting",
                        "message": message,
                    }),
                ))
            } else {
                Some((
                    EVENT_CORE,
                    json!({
                        "type": "notification",
                        "level": level,
                        "message": message,
                    }),
                ))
            }
        }
        BackendEvent::Update(state) => Some((EVENT_UPDATE, json!(state))),
        BackendEvent::Confirmation(req) => Some((EVENT_CONFIRMATION, json!(req))),
    }
}

/// Spawns a background Tokio task forwarding all `VoztraCore` broadcast events to the WebView.
pub fn spawn_event_bridge(app: AppHandle, core: VoztraCore) {
    let mut rx = core.subscribe();
    tauri::async_runtime::spawn(async move {
        // Push an initial snapshot immediately after attaching so early listeners synchronize.
        let initial = core.snapshot().await;
        if let Some((channel, payload)) = backend_event_to_wire(BackendEvent::Snapshot(initial)) {
            let _ = app.emit(channel, payload);
        }
        let initial_update = core.update_state().await;
        if let Some((channel, payload)) =
            backend_event_to_wire(BackendEvent::Update(initial_update))
        {
            let _ = app.emit(channel, payload);
        }

        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let Some((channel, payload)) = backend_event_to_wire(event)
                        && let Err(err) = app.emit(channel, payload)
                    {
                        warn!("failed to emit {channel} event: {err}");
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!("core event bridge lagged by {skipped} events; resyncing snapshot");
                    let snap = core.snapshot().await;
                    if let Some((channel, payload)) =
                        backend_event_to_wire(BackendEvent::Snapshot(snap))
                    {
                        let _ = app.emit(channel, payload);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    break;
                }
            }
        }
        error!("core event bridge channel closed");
    });
}

// ---------------------------------------------------------------------------
// Snapshot & File Selection
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn snapshot(state: State<'_, CoreState>) -> Result<Snapshot, String> {
    let core = state.get().await?;
    Ok(core.snapshot().await)
}

#[tauri::command]
pub async fn select_files(
    app: AppHandle,
    state: State<'_, CoreState>,
) -> Result<Vec<AudioFile>, String> {
    let core = state.get().await?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Audio & Video", MEDIA_EXTENSIONS)
        .add_filter("Audio", AUDIO_EXTENSIONS)
        .add_filter("Video", VIDEO_EXTENSIONS)
        .pick_files(move |files| {
            let _ = tx.send(files);
        });
    let picked = rx.await.map_err(|_| "File picker cancelled.".to_string())?;
    let Some(picked_files) = picked else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::with_capacity(picked_files.len());
    for file_path in picked_files {
        match file_path.into_path() {
            Ok(p) => paths.push(p),
            Err(err) => return Err(format!("Unsupported file path returned by dialog: {err}")),
        }
    }
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    core.import_paths(paths).await.map_err(err_str)
}

#[tauri::command]
pub async fn import_paths(
    state: State<'_, CoreState>,
    paths: Vec<String>,
) -> Result<Vec<AudioFile>, String> {
    let core = state.get().await?;
    let path_bufs = paths.into_iter().map(PathBuf::from).collect();
    core.import_paths(path_bufs).await.map_err(err_str)
}

// ---------------------------------------------------------------------------
// Transcription Queue & History
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn start_request(
    state: State<'_, CoreState>,
    file_ids: Vec<String>,
    options: Options,
) -> Result<Snapshot, String> {
    let core = state.get().await?;
    core.start_request_by_ids(file_ids, options)
        .await
        .map_err(err_str)?;
    Ok(core.snapshot().await)
}

#[tauri::command]
pub async fn start_single(
    state: State<'_, CoreState>,
    file_id: String,
    options: Options,
) -> Result<Job, String> {
    let core = state.get().await?;
    let request = core
        .start_request_by_ids(vec![file_id], options)
        .await
        .map_err(err_str)?;
    let job_id = request
        .job_ids
        .first()
        .ok_or_else(|| "Request did not create a job.".to_string())?;
    core.get_job(job_id)
        .await
        .map_err(err_str)?
        .ok_or_else(|| format!("Job '{job_id}' not found after creation."))
}

#[tauri::command]
pub async fn cancel(state: State<'_, CoreState>) -> Result<(), String> {
    let core = state.get().await?;
    core.cancel().await.map_err(err_str)
}

#[tauri::command]
pub async fn rename_entry(
    state: State<'_, CoreState>,
    kind: String,
    id: String,
    title: String,
) -> Result<Snapshot, String> {
    let core = state.get().await?;
    let rename_kind = match kind.trim().to_ascii_lowercase().as_str() {
        "request" => RenameKind::Request,
        "job" => RenameKind::Job,
        other => {
            return Err(format!(
                "Invalid rename kind '{other}' (expected 'request' or 'job')."
            ));
        }
    };
    core.rename(rename_kind, &id, &title)
        .await
        .map_err(err_str)?;
    Ok(core.snapshot().await)
}

#[tauri::command]
pub async fn delete_job(state: State<'_, CoreState>, id: String) -> Result<Snapshot, String> {
    let core = state.get().await?;
    core.delete_job(&id).await.map_err(err_str)?;
    Ok(core.snapshot().await)
}

#[tauri::command]
pub async fn delete_request(state: State<'_, CoreState>, id: String) -> Result<Snapshot, String> {
    let core = state.get().await?;
    core.delete_request(&id).await.map_err(err_str)?;
    Ok(core.snapshot().await)
}

#[tauri::command]
pub async fn search_history(
    state: State<'_, CoreState>,
    query: String,
) -> Result<Vec<Job>, String> {
    let core = state.get().await?;
    core.search_history_jobs(&query).await.map_err(err_str)
}

// ---------------------------------------------------------------------------
// Local Whisper Model Lifecycle
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn model_action(
    state: State<'_, CoreState>,
    action: ModelAction,
    model: Option<ModelId>,
    quantization: Option<ModelQuantization>,
    options: Option<Options>,
) -> Result<(), String> {
    let core = state.get().await?;
    match action {
        ModelAction::Load => {
            let mut opts = options.unwrap_or_else(|| core.get_settings().default_options);
            if let Some(m) = model {
                opts.model = m;
            }
            if let Some(q) = quantization {
                opts.quantization = Some(q);
                opts.compute_type = q.as_str().to_string();
            }
            core.load_model(opts).await.map_err(err_str)?;
            Ok(())
        }
        ModelAction::Unload => core.unload_model().await.map_err(err_str),
        ModelAction::Download => {
            let m = model.ok_or_else(|| "Model ID is required for download.".to_string())?;
            core.download_model(m, quantization)
                .await
                .map_err(err_str)?;
            Ok(())
        }
        ModelAction::Delete => {
            let m = model.ok_or_else(|| "Model ID is required for delete.".to_string())?;
            core.delete_model(m, quantization).await.map_err(err_str)?;
            Ok(())
        }
        ModelAction::Catalog => {
            core.refresh_catalog().await.map_err(err_str)?;
            Ok(())
        }
        ModelAction::Metadata => {
            let m = model.ok_or_else(|| "Model ID is required for metadata.".to_string())?;
            core.model_metadata(m, quantization)
                .await
                .map_err(err_str)?;
            Ok(())
        }
        ModelAction::Benchmark => {
            core.run_benchmark().await.map_err(err_str)?;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Engine Profiles & Remote APIs
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn switch_engine(state: State<'_, CoreState>, id: String) -> Result<(), String> {
    let core = state.get().await?;
    core.switch_engine(&id).await.map_err(err_str)?;
    Ok(())
}

#[tauri::command]
pub async fn save_engine(
    state: State<'_, CoreState>,
    profile: EngineProfile,
    key: Option<String>,
    remember: Option<bool>,
) -> Result<EngineProfile, String> {
    let core = state.get().await?;
    core.save_engine_preserving(profile, key.as_deref(), remember)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn apply_engine(
    state: State<'_, CoreState>,
    profile: EngineProfile,
    key: Option<String>,
) -> Result<Option<EngineProfile>, String> {
    let core = state.get().await?;
    let draft = core
        .apply_engine(profile, key.as_deref())
        .await
        .map_err(err_str)?;
    Ok(Some(draft))
}

#[tauri::command]
pub async fn discard_engine_draft(state: State<'_, CoreState>, id: String) -> Result<(), String> {
    let core = state.get().await?;
    core.discard_engine_draft(&id).await;
    Ok(())
}

#[tauri::command]
pub async fn delete_engine(state: State<'_, CoreState>, id: String) -> Result<(), String> {
    let core = state.get().await?;
    core.delete_engine(&id).await.map_err(err_str)
}

#[tauri::command]
pub async fn engine_models(
    state: State<'_, CoreState>,
    id: String,
) -> Result<Vec<RemoteModel>, String> {
    let core = state.get().await?;
    let profile = core.get_engine_profile(&id).map_err(err_str)?;
    core.engine_models(profile, None).await.map_err(err_str)
}

#[tauri::command]
pub async fn test_engine(state: State<'_, CoreState>, id: String) -> Result<EngineTest, String> {
    let core = state.get().await?;
    let profile = core.get_engine_profile(&id).map_err(err_str)?;
    core.test_engine(profile, None).await.map_err(err_str)
}

// ---------------------------------------------------------------------------
// Native Microphone Capture (`cpal`)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_microphones(
    state: State<'_, CoreState>,
) -> Result<Vec<MicrophoneDevice>, String> {
    let core = state.get().await?;
    let devices = tokio::task::spawn_blocking(move || core.list_input_devices())
        .await
        .map_err(|err| format!("Failed to enumerate microphones: {err}"))?;
    Ok(devices
        .into_iter()
        .map(|d| MicrophoneDevice {
            id: d.id,
            name: d.name,
            is_default: d.is_default,
        })
        .collect())
}

#[tauri::command]
pub async fn start_microphone(
    state: State<'_, CoreState>,
    device_id: Option<String>,
) -> Result<String, String> {
    let core = state.get().await?;
    let snap = core.snapshot().await;
    let options = snap
        .loaded
        .unwrap_or_else(|| core.get_settings().default_options);
    let job = core
        .start_microphone(device_id, options)
        .await
        .map_err(err_str)?;
    Ok(job.id)
}

#[tauri::command]
pub async fn finish_microphone(state: State<'_, CoreState>, _job_id: String) -> Result<(), String> {
    let core = state.get().await?;
    core.finish_microphone().await.map_err(err_str)
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn export_job(
    app: AppHandle,
    state: State<'_, CoreState>,
    job_id: String,
    format: String,
    segments: Vec<Segment>,
) -> Result<bool, String> {
    let core = state.get().await?;
    let export_fmt = ExportFormat::parse(&format).map_err(err_str)?;
    let ext = export_fmt.extension();

    let stem = core
        .get_job(&job_id)
        .await
        .map_err(err_str)?
        .and_then(|j| j.display_name.or(Some(j.file.name)))
        .unwrap_or_else(|| "transcription".to_string());
    let clean_stem = PathBuf::from(&stem)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "transcription".to_string());
    let default_name = format!("{clean_stem}.{ext}");

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_file_name(default_name)
        .add_filter(export_fmt.filter_name(), &[ext])
        .save_file(move |file| {
            let _ = tx.send(file);
        });

    let picked = rx.await.map_err(|_| "Save dialog cancelled.".to_string())?;
    let Some(file_path) = picked else {
        return Ok(false);
    };
    let target_path = file_path
        .into_path()
        .map_err(|err| format!("Unsupported save path returned by dialog: {err}"))?;

    core.export_job_async(&job_id, export_fmt, Some(segments), target_path)
        .await
        .map_err(err_str)?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Updates, Confirmations & External Links
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn updates_snapshot(state: State<'_, CoreState>) -> Result<UpdateState, String> {
    let core = state.get().await?;
    Ok(core.update_state().await)
}

#[tauri::command]
pub async fn update_command(
    state: State<'_, CoreState>,
    command: UpdateCommand,
) -> Result<UpdateState, String> {
    let core = state.get().await?;
    core.run_update_command(command).await.map_err(err_str)
}

#[tauri::command]
pub async fn set_automatic_updates(
    state: State<'_, CoreState>,
    value: bool,
) -> Result<UpdateState, String> {
    let core = state.get().await?;
    core.set_automatic_updates(value).await.map_err(err_str)
}

#[tauri::command]
pub async fn answer_confirmation(
    state: State<'_, CoreState>,
    id: String,
    accepted: bool,
) -> Result<(), String> {
    let core = state.get().await?;
    core.answer_confirmation(&id, accepted).await;
    Ok(())
}

#[tauri::command]
pub async fn open_reference(app: AppHandle, url: String) -> Result<(), String> {
    let validated = validate_reference_url(&url)?;
    app.opener()
        .open_url(validated, None::<&str>)
        .map_err(err_str)
}

// ---------------------------------------------------------------------------
// Settings & i18n
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_settings(state: State<'_, CoreState>) -> Result<AppSettings, String> {
    let core = state.get().await?;
    Ok(core.get_settings())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, CoreState>,
    theme: Option<String>,
    locale: Option<String>,
) -> Result<AppSettings, String> {
    let core = state.get().await?;
    core.update_settings_fields(theme, locale)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn i18n_snapshot(state: State<'_, CoreState>) -> Result<I18nPayload, String> {
    let core = state.get().await?;
    let (locale, locales, strings, locales_dir) =
        tokio::task::spawn_blocking(move || core.i18n_payload_data())
            .await
            .map_err(|err| format!("Failed to load i18n payload: {err}"))?;
    Ok(build_i18n_payload(locale, locales, strings, locales_dir))
}

#[tauri::command]
pub async fn set_locale(state: State<'_, CoreState>, code: String) -> Result<I18nPayload, String> {
    let core = state.get().await?;
    let (locale, locales, strings, locales_dir) = core.set_locale(&code).await.map_err(err_str)?;
    Ok(build_i18n_payload(locale, locales, strings, locales_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use voztra_protocol::{Metrics, ModelState};

    #[test]
    fn validate_reference_url_allows_only_http_and_https() {
        assert_eq!(
            validate_reference_url("https://github.com/gabriexlss/voztra").unwrap(),
            "https://github.com/gabriexlss/voztra"
        );
        assert_eq!(
            validate_reference_url("http://localhost:8080/docs").unwrap(),
            "http://localhost:8080/docs"
        );
        assert!(validate_reference_url("").is_err());
        assert!(validate_reference_url("javascript:alert(1)").is_err());
        assert!(validate_reference_url("file:///etc/passwd").is_err());
        assert!(validate_reference_url("data:text/html,hi").is_err());
        assert!(validate_reference_url("ftp://example.com/file").is_err());
        assert!(validate_reference_url("https://example.com/\nheader").is_err());
    }

    #[test]
    fn backend_event_to_wire_matches_frozen_v15_shapes() {
        let snap = Snapshot {
            engines: None,
            requests: Vec::new(),
            active_job_id: None,
            model_state: ModelState::Unloaded,
            loaded: None,
            operation: None,
            operation_id: None,
            operation_model: None,
            models: Vec::new(),
            observations: Vec::new(),
            cpu_name: "CPU".into(),
            total_ram: 1024,
            ready: true,
            devices: Vec::new(),
            threads: 4,
            jobs: Vec::new(),
            error: None,
        };
        let (ch, val) = backend_event_to_wire(BackendEvent::Snapshot(snap)).unwrap();
        assert_eq!(ch, EVENT_CORE);
        assert_eq!(val["type"], "state");
        assert!(val["snapshot"].is_object());

        let (ch, val) = backend_event_to_wire(BackendEvent::Metrics(Metrics {
            cpu: 10.0,
            app_cpu: 2.0,
            ram: 500,
            total_ram: 1000,
            app_ram: 100,
            core_ram: 80,
            memory_kind: "rss".into(),
            gpus: Vec::new(),
        }))
        .unwrap();
        assert_eq!(ch, EVENT_CORE);
        assert_eq!(val["type"], "metrics");
        assert_eq!(val["coreRam"], 80);
        assert_eq!(val["memoryKind"], "rss");

        let (ch, val) = backend_event_to_wire(BackendEvent::Progress {
            job_id: "j1".into(),
            percent: Some(42.5),
            processed: Some(12.0),
            duration: Some(30.0),
            elapsed: Some(3.0),
            speed: Some(4.0),
            eta: Some(4.5),
        })
        .unwrap();
        assert_eq!(ch, EVENT_CORE);
        assert_eq!(val["type"], "progress");
        assert_eq!(val["jobId"], "j1");
        assert_eq!(val["percent"], 42.5);

        let (ch, val) = backend_event_to_wire(BackendEvent::Download {
            model: ModelId::Small,
            quantization: Some(ModelQuantization::Q8_0),
            percent: 75.0,
            message: "Downloading…".into(),
        })
        .unwrap();
        assert_eq!(ch, EVENT_CORE);
        assert_eq!(val["type"], "download");
        assert_eq!(val["model"], "small");
        assert_eq!(val["quantization"], "q8_0");
        assert_eq!(val["percent"], 75.0);

        let (_, val) = backend_event_to_wire(BackendEvent::Error {
            job_id: None,
            message: "crash".into(),
        })
        .unwrap();
        assert_eq!(val["type"], "fatal");
        assert_eq!(val["message"], "crash");

        let (_, val) = backend_event_to_wire(BackendEvent::Error {
            job_id: Some("j2".into()),
            message: "oops".into(),
        })
        .unwrap();
        assert_eq!(val["type"], "error");
        assert_eq!(val["jobId"], "j2");

        let (_, val) = backend_event_to_wire(BackendEvent::Notification {
            level: "restarting".into(),
            message: "Restarting…".into(),
        })
        .unwrap();
        assert_eq!(val["type"], "restarting");
    }
}
