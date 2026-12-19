//! Live `CoreBridge` adapter connecting `voztra-ui` to [`VoztraCore`].

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, mpsc};

use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use voztra_core::{BackendEvent as CoreEvent, RenameKind as CoreRenameKind, VoztraCore};
use voztra_protocol::{
    AudioFile, EngineProfile, EngineTest, Job, ModelAction, ModelId, ModelQuantization, Options,
    RemoteModel, Segment, Snapshot, UpdateCommand, UpdateState,
};
use voztra_storage::{ExportFormat as StorageExportFormat, ThemePreference};
use voztra_ui::{
    BackendEvent as UiEvent, CoreBridge, ExportFormat, MicrophoneDevice, RenameKind, ThemeMode,
};

const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "mp4", "flac", "ogg", "opus", "webm", "aac", "wma", "mkv", "mov", "avi",
];

/// Synchronous `voztra_ui::CoreBridge` backed by an async [`VoztraCore`] instance.
pub struct LiveCoreBridge {
    core: Arc<VoztraCore>,
    runtime: Handle,
}

impl LiveCoreBridge {
    pub fn new(core: Arc<VoztraCore>, runtime: Handle) -> Self {
        Self { core, runtime }
    }

    fn find_profile(&self, id: &str) -> Result<EngineProfile, String> {
        let snapshot = self.runtime.block_on(self.core.snapshot());
        snapshot
            .engines
            .and_then(|state| state.profiles.into_iter().find(|p| p.id == id))
            .ok_or_else(|| format!("Engine profile '{id}' not found"))
    }
}

impl CoreBridge for LiveCoreBridge {
    fn snapshot(&self) -> Snapshot {
        self.runtime.block_on(self.core.snapshot())
    }

    fn subscribe_events(&self) -> mpsc::Receiver<UiEvent> {
        let (tx, rx) = mpsc::channel();
        let mut core_rx = self.core.subscribe();

        self.runtime.spawn(async move {
            loop {
                match core_rx.recv().await {
                    Ok(event) => {
                        let mapped = match event {
                            CoreEvent::Snapshot(snap) => Some(UiEvent::Snapshot(Box::new(snap))),
                            CoreEvent::Metrics(metrics) => Some(UiEvent::Metrics(metrics)),
                            CoreEvent::Update(update) => Some(UiEvent::Updates(update)),
                            CoreEvent::Confirmation(req) => Some(UiEvent::Confirmation(req)),
                            CoreEvent::Error { message, .. } => Some(UiEvent::Error(message)),
                            CoreEvent::Notification { message, .. } => {
                                Some(UiEvent::Notice(message))
                            }
                            CoreEvent::Stage { .. }
                            | CoreEvent::Segment { .. }
                            | CoreEvent::Progress { .. }
                            | CoreEvent::Download { .. }
                            | CoreEvent::JobComplete { .. }
                            | CoreEvent::JobCancelled { .. } => None,
                        };
                        if let Some(ui_event) = mapped
                            && tx.send(ui_event).is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!("UI event forwarder lagged by {skipped} events");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });

        rx
    }

    fn select_files(&self) -> Result<Vec<AudioFile>, String> {
        let picked = rfd::FileDialog::new()
            .set_title("Select audio or video files")
            .add_filter("Audio & Video", AUDIO_EXTENSIONS)
            .pick_files();
        let Some(paths) = picked else {
            return Ok(Vec::new());
        };
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        self.import_paths(paths)
    }

    fn import_paths(&self, paths: Vec<PathBuf>) -> Result<Vec<AudioFile>, String> {
        self.runtime
            .block_on(self.core.import_paths(paths))
            .map_err(|e| e.to_string())
    }

    fn start_request(&self, file_ids: Vec<String>, options: Options) -> Result<(), String> {
        self.runtime
            .block_on(self.core.start_request_by_ids(file_ids, options))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn cancel(&self) -> Result<(), String> {
        self.runtime
            .block_on(self.core.cancel())
            .map_err(|e| e.to_string())
    }

    fn rename(&self, kind: RenameKind, id: String, title: String) -> Result<(), String> {
        let core_kind = match kind {
            RenameKind::Job => CoreRenameKind::Job,
            RenameKind::Request => CoreRenameKind::Request,
        };
        self.runtime
            .block_on(self.core.rename(core_kind, &id, &title))
            .map_err(|e| e.to_string())
    }

    fn delete_job(&self, id: String) -> Result<(), String> {
        self.runtime
            .block_on(self.core.delete_job(&id))
            .map_err(|e| e.to_string())
    }

    fn delete_request(&self, id: String) -> Result<(), String> {
        self.runtime
            .block_on(self.core.delete_request(&id))
            .map_err(|e| e.to_string())
    }

    fn search_history(&self, query: String) -> Result<Vec<Job>, String> {
        let hits = self
            .core
            .search_history(&query)
            .map_err(|e| e.to_string())?;
        let jobs = self.runtime.block_on(self.core.snapshot()).jobs;
        let ordered = hits
            .into_iter()
            .filter_map(|hit| jobs.iter().find(|j| j.id == hit.job_id).cloned())
            .collect();
        Ok(ordered)
    }

    fn model_action(
        &self,
        action: ModelAction,
        model: Option<ModelId>,
        quant: Option<ModelQuantization>,
        options: Option<Options>,
    ) -> Result<(), String> {
        match action {
            ModelAction::Load => {
                let load_opts = options.unwrap_or_else(|| {
                    let selected_model =
                        model.unwrap_or_else(|| self.core.get_settings().default_options.model);
                    let selected_quant = quant.unwrap_or_default();
                    Options {
                        model: selected_model,
                        compute_type: selected_quant.as_str().to_string(),
                        quantization: Some(selected_quant),
                        ..Options::default()
                    }
                });
                self.runtime
                    .block_on(self.core.load_model(load_opts))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            ModelAction::Unload => self
                .runtime
                .block_on(self.core.unload_model())
                .map_err(|e| e.to_string()),
            ModelAction::Download => {
                let target = model.ok_or_else(|| "Model is required for download".to_string())?;
                self.runtime
                    .block_on(self.core.download_model(target, quant))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            ModelAction::Delete => {
                let target = model.ok_or_else(|| "Model is required for delete".to_string())?;
                self.runtime
                    .block_on(self.core.delete_model(target, quant))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            ModelAction::Catalog => self
                .runtime
                .block_on(self.core.refresh_catalog())
                .map(|_| ())
                .map_err(|e| e.to_string()),
            ModelAction::Metadata => {
                let target = model.ok_or_else(|| "Model is required for metadata".to_string())?;
                self.runtime
                    .block_on(self.core.model_metadata(target, quant))
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            ModelAction::Benchmark => self
                .runtime
                .block_on(self.core.run_benchmark())
                .map(|_| ())
                .map_err(|e| e.to_string()),
        }
    }

    fn switch_engine(&self, id: String) -> Result<(), String> {
        self.runtime
            .block_on(self.core.switch_engine(&id))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn save_engine(
        &self,
        profile: EngineProfile,
        key: Option<String>,
        remember: bool,
    ) -> Result<EngineProfile, String> {
        self.runtime
            .block_on(self.core.save_engine(profile, key.as_deref(), remember))
            .map_err(|e| e.to_string())
    }

    fn apply_engine(&self, profile: EngineProfile, key: Option<String>) -> Result<(), String> {
        self.runtime
            .block_on(self.core.apply_engine(profile, key.as_deref()))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn discard_engine_draft(&self, id: String) -> Result<(), String> {
        self.runtime.block_on(self.core.discard_engine_draft(&id));
        Ok(())
    }

    fn delete_engine(&self, id: String) -> Result<(), String> {
        self.runtime
            .block_on(self.core.delete_engine(&id))
            .map_err(|e| e.to_string())
    }

    fn engine_models(&self, id: String) -> Result<Vec<RemoteModel>, String> {
        let profile = self.find_profile(&id)?;
        self.runtime
            .block_on(self.core.engine_models(profile, None))
            .map_err(|e| e.to_string())
    }

    fn test_engine(&self, id: String) -> Result<EngineTest, String> {
        let profile = self.find_profile(&id)?;
        self.runtime
            .block_on(self.core.test_engine(profile, None))
            .map_err(|e| e.to_string())
    }

    fn list_microphones(&self) -> Result<Vec<MicrophoneDevice>, String> {
        Ok(self
            .core
            .list_input_devices()
            .into_iter()
            .map(|dev| MicrophoneDevice {
                id: dev.id,
                name: dev.name,
                is_default: dev.is_default,
            })
            .collect())
    }

    fn start_microphone(&self, device_id: Option<String>) -> Result<String, String> {
        let options = self.core.get_settings().default_options;
        self.runtime
            .block_on(self.core.start_microphone(device_id, options))
            .map(|job| job.id)
            .map_err(|e| e.to_string())
    }

    fn finish_microphone(&self, _job_id: String) -> Result<(), String> {
        self.runtime
            .block_on(self.core.finish_microphone())
            .map_err(|e| e.to_string())
    }

    fn export_job(
        &self,
        job_id: String,
        format: ExportFormat,
        segments: Vec<Segment>,
    ) -> Result<Option<PathBuf>, String> {
        let storage_format = match format {
            ExportFormat::Txt => StorageExportFormat::Txt,
            ExportFormat::Srt => StorageExportFormat::Srt,
            ExportFormat::Vtt => StorageExportFormat::Vtt,
            ExportFormat::Json => StorageExportFormat::Json,
        };
        let suggested = format!("{job_id}.{}", format.extension());
        let target = rfd::FileDialog::new()
            .set_title("Export transcript")
            .set_file_name(&suggested)
            .add_filter(format.label(), &[format.extension()])
            .save_file();
        let Some(path) = target else {
            return Ok(None);
        };
        self.core
            .export_job(&job_id, storage_format, Some(segments), &path)
            .map_err(|e| e.to_string())?;
        Ok(Some(path))
    }

    fn updates_snapshot(&self) -> UpdateState {
        self.runtime.block_on(self.core.update_state())
    }

    fn update_command(&self, cmd: UpdateCommand) -> Result<(), String> {
        self.runtime
            .block_on(self.core.run_update_command(cmd))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn set_automatic_updates(&self, enabled: bool) -> Result<(), String> {
        self.runtime
            .block_on(self.core.update_settings(|s| s.auto_updates = enabled))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn answer_confirmation(&self, id: String, accepted: bool) -> Result<(), String> {
        let _ = self
            .runtime
            .block_on(self.core.answer_confirmation(&id, accepted));
        Ok(())
    }

    fn open_reference(&self, url: String) -> Result<(), String> {
        let trimmed = url.trim();
        if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
            return Err("Only http:// and https:// URLs can be opened".to_string());
        }
        #[cfg(target_os = "linux")]
        let status = Command::new("xdg-open").arg(trimmed).spawn();
        #[cfg(target_os = "macos")]
        let status = Command::new("open").arg(trimmed).spawn();
        #[cfg(target_os = "windows")]
        let status = Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .spawn();

        status
            .map(|_| ())
            .map_err(|e| format!("Failed to open URL '{trimmed}': {e}"))
    }

    fn update_settings(&self, theme: ThemeMode, locale: String) -> Result<(), String> {
        let pref = match theme {
            ThemeMode::Light => ThemePreference::Light,
            ThemeMode::Dark => ThemePreference::Dark,
        };
        self.runtime
            .block_on(self.core.update_settings(|s| {
                s.theme = pref;
                s.locale = locale;
            }))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
