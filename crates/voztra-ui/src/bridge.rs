//! Decoupled backend bridge trait (`CoreBridge`) and `MockCoreBridge` for tests and previews.
//!
//! `voztra-ui` depends only on `voztra-protocol`, `voztra-i18n`, `voztra-telemetry`,
//! and standard library types here so `voztra-app` can wire `LiveCoreBridge(Arc<VoztraCore>)`
//! cleanly during integration without coupling UI modules to core internals.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use voztra_protocol::{
    AudioFile, ConfirmationRequest, Device, DeviceKind, EngineProfile, EngineProvider, EngineState,
    EngineTest, GpuMetrics, Job, JobStatus, Metrics, ModelAction, ModelEntry, ModelId,
    ModelQuantization, ModelState, Options, QuantizationStatus, RemoteModel, Segment, Snapshot,
    UpdateCommand, UpdateMode, UpdateState, UpdateStatus,
};

use crate::theme::ThemeMode;

/// Target entity category for rename actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameKind {
    Job,
    Request,
}

/// Supported transcript export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Txt,
    Srt,
    Vtt,
    Json,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [Self::Txt, Self::Srt, Self::Vtt, Self::Json];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Txt => "TXT",
            Self::Srt => "SRT",
            Self::Vtt => "VTT",
            Self::Json => "JSON",
        }
    }
}

/// Input audio device metadata reported for microphone capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Push events emitted from the backend to [`crate::state::AppState`].
#[derive(Debug, Clone)]
pub enum BackendEvent {
    Snapshot(Box<Snapshot>),
    Metrics(Metrics),
    Updates(UpdateState),
    Confirmation(ConfirmationRequest),
    ConfirmationCleared(String),
    Error(String),
    Notice(String),
}

/// Trait abstracting every UI-to-backend operation across Voztra 2.0.
pub trait CoreBridge: Send + Sync + 'static {
    fn snapshot(&self) -> Snapshot;
    fn subscribe_events(&self) -> mpsc::Receiver<BackendEvent>;

    fn select_files(&self) -> Result<Vec<AudioFile>, String>;
    fn import_paths(&self, paths: Vec<PathBuf>) -> Result<Vec<AudioFile>, String>;
    fn start_request(&self, file_ids: Vec<String>, options: Options) -> Result<(), String>;
    fn cancel(&self) -> Result<(), String>;

    fn rename(&self, kind: RenameKind, id: String, title: String) -> Result<(), String>;
    fn delete_job(&self, id: String) -> Result<(), String>;
    fn delete_request(&self, id: String) -> Result<(), String>;
    fn search_history(&self, query: String) -> Result<Vec<Job>, String>;

    fn model_action(
        &self,
        action: ModelAction,
        model: Option<ModelId>,
        quant: Option<ModelQuantization>,
        options: Option<Options>,
    ) -> Result<(), String>;

    fn switch_engine(&self, id: String) -> Result<(), String>;
    fn save_engine(
        &self,
        profile: EngineProfile,
        key: Option<String>,
        remember: bool,
    ) -> Result<EngineProfile, String>;
    fn apply_engine(&self, profile: EngineProfile, key: Option<String>) -> Result<(), String>;
    fn discard_engine_draft(&self, id: String) -> Result<(), String>;
    fn delete_engine(&self, id: String) -> Result<(), String>;
    fn engine_models(&self, id: String) -> Result<Vec<RemoteModel>, String>;
    fn test_engine(&self, id: String) -> Result<EngineTest, String>;

    fn list_microphones(&self) -> Result<Vec<MicrophoneDevice>, String>;
    fn start_microphone(&self, device_id: Option<String>) -> Result<String, String>;
    fn finish_microphone(&self, job_id: String) -> Result<(), String>;

    fn export_job(
        &self,
        job_id: String,
        format: ExportFormat,
        segments: Vec<Segment>,
    ) -> Result<Option<PathBuf>, String>;

    fn updates_snapshot(&self) -> UpdateState;
    fn update_command(&self, cmd: UpdateCommand) -> Result<(), String>;
    fn set_automatic_updates(&self, enabled: bool) -> Result<(), String>;

    fn answer_confirmation(&self, id: String, accepted: bool) -> Result<(), String>;
    fn open_reference(&self, url: String) -> Result<(), String>;
    fn update_settings(&self, theme: ThemeMode, locale: String) -> Result<(), String>;
}

/// Recorded calls stored by [`MockCoreBridge`] for unit assertions.
#[derive(Debug)]
pub struct MockState {
    pub snapshot: Snapshot,
    pub updates: UpdateState,
    pub last_settings: Option<(ThemeMode, String)>,
    pub imported_paths: Vec<PathBuf>,
    pub exported_jobs: Vec<(String, ExportFormat, Vec<Segment>)>,
    pub answered_confirmations: Vec<(String, bool)>,
    pub switched_engines: Vec<String>,
    pub subscribers: Vec<mpsc::Sender<BackendEvent>>,
}

/// In-memory mock implementation of [`CoreBridge`] for tests and standalone UI preview.
#[derive(Clone)]
pub struct MockCoreBridge {
    inner: Arc<Mutex<MockState>>,
}

impl Default for MockCoreBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl MockCoreBridge {
    /// Creates a mock bridge populated with realistic local Whisper catalog & device fixtures.
    pub fn new() -> Self {
        let snapshot = default_mock_snapshot();
        let updates = UpdateState {
            version: env!("CARGO_PKG_VERSION").to_string(),
            mode: UpdateMode::Development,
            data_path: "~/.local/share/transcrevedor".to_string(),
            automatic: false,
            status: UpdateStatus::Current,
            available_version: None,
            percent: None,
            message: None,
            checked_at: None,
        };
        Self {
            inner: Arc::new(Mutex::new(MockState {
                snapshot,
                updates,
                ..MockState::default()
            })),
        }
    }

    /// Creates a mock bridge starting from a custom [`Snapshot`].
    pub fn with_snapshot(snapshot: Snapshot) -> Self {
        let bridge = Self::new();
        bridge.inner.lock().unwrap().snapshot = snapshot;
        bridge
    }

    /// Broadcasts a synthetic [`BackendEvent`] to all active subscribers.
    pub fn emit(&self, event: BackendEvent) {
        let mut inner = self.inner.lock().unwrap();
        match &event {
            BackendEvent::Snapshot(snap) => inner.snapshot = (**snap).clone(),
            BackendEvent::Updates(upd) => inner.updates = upd.clone(),
            _ => {}
        }
        inner
            .subscribers
            .retain(|tx| tx.send(event.clone()).is_ok());
    }

    /// Inspects recorded state in tests.
    pub fn inspect<R>(&self, f: impl FnOnce(&MockState) -> R) -> R {
        let guard = self.inner.lock().unwrap();
        f(&guard)
    }

    /// Returns a sample [`Metrics`] frame for preview/testing.
    pub fn sample_metrics() -> Metrics {
        Metrics {
            cpu: 34.5,
            app_cpu: 11.2,
            ram: 9 * 1024 * 1024 * 1024,
            total_ram: 32 * 1024 * 1024 * 1024,
            app_ram: 1450 * 1024 * 1024,
            core_ram: 1180 * 1024 * 1024,
            memory_kind: "USS".to_string(),
            gpus: vec![GpuMetrics {
                index: 0,
                name: Some("NVIDIA GeForce RTX 4060".to_string()),
                usage: 28.0,
                used: 2560 * 1024 * 1024,
                total: 8192 * 1024 * 1024,
                app_used: Some(1024 * 1024 * 1024),
                app_usage: Some(12.5),
            }],
        }
    }
}

impl CoreBridge for MockCoreBridge {
    fn snapshot(&self) -> Snapshot {
        self.inner.lock().unwrap().snapshot.clone()
    }

    fn subscribe_events(&self) -> mpsc::Receiver<BackendEvent> {
        let (tx, rx) = mpsc::channel();
        self.inner.lock().unwrap().subscribers.push(tx);
        rx
    }

    fn select_files(&self) -> Result<Vec<AudioFile>, String> {
        Ok(Vec::new())
    }

    fn import_paths(&self, paths: Vec<PathBuf>) -> Result<Vec<AudioFile>, String> {
        let mut inner = self.inner.lock().unwrap();
        let files: Vec<AudioFile> = paths
            .into_iter()
            .enumerate()
            .map(|(idx, path)| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("audio-{idx}.wav"));
                let file = AudioFile {
                    id: format!("mock-file-{}", inner.imported_paths.len() + 1),
                    name,
                    path: path.to_string_lossy().into_owned(),
                };
                inner.imported_paths.push(path);
                file
            })
            .collect();
        Ok(files)
    }

    fn start_request(&self, _file_ids: Vec<String>, _options: Options) -> Result<(), String> {
        Ok(())
    }

    fn cancel(&self) -> Result<(), String> {
        Ok(())
    }

    fn rename(&self, kind: RenameKind, id: String, title: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        match kind {
            RenameKind::Job => {
                if let Some(job) = inner.snapshot.jobs.iter_mut().find(|j| j.id == id) {
                    job.display_name = Some(title);
                }
            }
            RenameKind::Request => {
                if let Some(req) = inner.snapshot.requests.iter_mut().find(|r| r.id == id) {
                    req.title = title;
                }
            }
        }
        let snap = inner.snapshot.clone();
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::Snapshot(Box::new(snap.clone())))
                .is_ok()
        });
        Ok(())
    }

    fn delete_job(&self, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.snapshot.jobs.retain(|j| j.id != id);
        let snap = inner.snapshot.clone();
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::Snapshot(Box::new(snap.clone())))
                .is_ok()
        });
        Ok(())
    }

    fn delete_request(&self, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.snapshot.requests.retain(|r| r.id != id);
        let snap = inner.snapshot.clone();
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::Snapshot(Box::new(snap.clone())))
                .is_ok()
        });
        Ok(())
    }

    fn search_history(&self, query: String) -> Result<Vec<Job>, String> {
        let needle = query.trim().to_ascii_lowercase();
        let inner = self.inner.lock().unwrap();
        if needle.is_empty() {
            return Ok(inner.snapshot.jobs.clone());
        }
        Ok(inner
            .snapshot
            .jobs
            .iter()
            .filter(|job| {
                job.display_name
                    .as_deref()
                    .unwrap_or(&job.file.name)
                    .to_ascii_lowercase()
                    .contains(&needle)
                    || job
                        .segments
                        .iter()
                        .any(|seg| seg.text.to_ascii_lowercase().contains(&needle))
            })
            .cloned()
            .collect())
    }

    fn model_action(
        &self,
        action: ModelAction,
        model: Option<ModelId>,
        quant: Option<ModelQuantization>,
        options: Option<Options>,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        match action {
            ModelAction::Load => {
                inner.snapshot.model_state = ModelState::Loaded;
                inner.snapshot.loaded = options.or_else(|| {
                    model.map(|m| {
                        let q = quant.unwrap_or_default();
                        Options {
                            model: m,
                            compute_type: q.as_str().to_string(),
                            quantization: Some(q),
                            ..Options::default()
                        }
                    })
                });
            }
            ModelAction::Unload => {
                inner.snapshot.model_state = ModelState::Unloaded;
                inner.snapshot.loaded = None;
            }
            _ => {}
        }
        let snap = inner.snapshot.clone();
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::Snapshot(Box::new(snap.clone())))
                .is_ok()
        });
        Ok(())
    }

    fn switch_engine(&self, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.switched_engines.push(id.clone());
        if let Some(engines) = inner.snapshot.engines.as_mut() {
            engines.active_id = id;
        }
        let snap = inner.snapshot.clone();
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::Snapshot(Box::new(snap.clone())))
                .is_ok()
        });
        Ok(())
    }

    fn save_engine(
        &self,
        profile: EngineProfile,
        _key: Option<String>,
        _remember: bool,
    ) -> Result<EngineProfile, String> {
        Ok(profile)
    }

    fn apply_engine(&self, _profile: EngineProfile, _key: Option<String>) -> Result<(), String> {
        Ok(())
    }

    fn discard_engine_draft(&self, _id: String) -> Result<(), String> {
        Ok(())
    }

    fn delete_engine(&self, id: String) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(engines) = inner.snapshot.engines.as_mut() {
            if engines.active_id == id {
                return Err("Cannot delete active engine profile".to_string());
            }
            engines.profiles.retain(|p| p.id != id);
        }
        Ok(())
    }

    fn engine_models(&self, _id: String) -> Result<Vec<RemoteModel>, String> {
        Ok(Vec::new())
    }

    fn test_engine(&self, _id: String) -> Result<EngineTest, String> {
        Ok(EngineTest {
            text: "ok".to_string(),
            elapsed: 0.42,
            model: "mock-model".to_string(),
            usage: None,
        })
    }

    fn list_microphones(&self) -> Result<Vec<MicrophoneDevice>, String> {
        Ok(vec![MicrophoneDevice {
            id: "default".to_string(),
            name: "Default Microphone".to_string(),
            is_default: true,
        }])
    }

    fn start_microphone(&self, _device_id: Option<String>) -> Result<String, String> {
        Ok("mock-mic-job-1".to_string())
    }

    fn finish_microphone(&self, _job_id: String) -> Result<(), String> {
        Ok(())
    }

    fn export_job(
        &self,
        job_id: String,
        format: ExportFormat,
        segments: Vec<Segment>,
    ) -> Result<Option<PathBuf>, String> {
        let mut inner = self.inner.lock().unwrap();
        let path = PathBuf::from(format!("/tmp/{job_id}.{}", format.extension()));
        inner.exported_jobs.push((job_id, format, segments));
        Ok(Some(path))
    }

    fn updates_snapshot(&self) -> UpdateState {
        self.inner.lock().unwrap().updates.clone()
    }

    fn update_command(&self, _cmd: UpdateCommand) -> Result<(), String> {
        Ok(())
    }

    fn set_automatic_updates(&self, enabled: bool) -> Result<(), String> {
        self.inner.lock().unwrap().updates.automatic = enabled;
        Ok(())
    }

    fn answer_confirmation(&self, id: String, accepted: bool) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.answered_confirmations.push((id.clone(), accepted));
        inner.subscribers.retain(|tx| {
            tx.send(BackendEvent::ConfirmationCleared(id.clone()))
                .is_ok()
        });
        Ok(())
    }

    fn open_reference(&self, _url: String) -> Result<(), String> {
        Ok(())
    }

    fn update_settings(&self, theme: ThemeMode, locale: String) -> Result<(), String> {
        self.inner.lock().unwrap().last_settings = Some((theme, locale));
        Ok(())
    }
}

/// Builds a realistic default snapshot for mock preview and tests.
pub fn default_mock_snapshot() -> Snapshot {
    let quants = |installed: &[ModelQuantization], base_bytes: u64| {
        ModelQuantization::ALL
            .into_iter()
            .map(|quantization| {
                let size = (base_bytes as f64 * quantization.size_multiplier()).round() as u64;
                QuantizationStatus {
                    quantization,
                    installed: installed.contains(&quantization),
                    partial: false,
                    bytes: size,
                    download_bytes: size,
                    path: None,
                }
            })
            .collect()
    };

    Snapshot {
        engines: Some(EngineState {
            active_id: "whisper".to_string(),
            profiles: vec![EngineProfile {
                id: "openai-default".to_string(),
                name: "OpenAI API".to_string(),
                provider: EngineProvider::Openai,
                model: "whisper-1".to_string(),
                has_key: Some(true),
                ..EngineProfile::default()
            }],
            secure_storage: true,
        }),
        requests: Vec::new(),
        active_job_id: None,
        model_state: ModelState::Unloaded,
        loaded: None,
        operation: None,
        operation_id: None,
        operation_model: None,
        models: vec![
            ModelEntry {
                name: "Small".to_string(),
                id: ModelId::Small,
                bytes: 488 * 1024 * 1024,
                installed: true,
                partial: false,
                download_bytes: 264 * 1024 * 1024,
                estimated: true,
                custom: false,
                quantizations: quants(
                    &[ModelQuantization::Q5_1, ModelQuantization::Q8_0],
                    488 * 1024 * 1024,
                ),
                error: None,
            },
            ModelEntry {
                name: "Medium".to_string(),
                id: ModelId::Medium,
                bytes: 1530 * 1024 * 1024,
                installed: false,
                partial: false,
                download_bytes: 826 * 1024 * 1024,
                estimated: true,
                custom: false,
                quantizations: quants(&[], 1530 * 1024 * 1024),
                error: None,
            },
        ],
        observations: Vec::new(),
        cpu_name: "AMD Ryzen 5 5600".to_string(),
        total_ram: 32 * 1024 * 1024 * 1024,
        ready: true,
        devices: vec![
            Device {
                id: "cpu".to_string(),
                name: "CPU (AMD Ryzen 5 5600)".to_string(),
                compute_types: vec![
                    "q4_0".into(),
                    "q5_0".into(),
                    "q5_1".into(),
                    "q8_0".into(),
                    "f16".into(),
                ],
                kind: DeviceKind::Cpu,
                backend: Some("cpu".to_string()),
                vram_total: None,
                vram_free: None,
            },
            Device {
                id: "vulkan:0".to_string(),
                name: "NVIDIA GeForce RTX 4060".to_string(),
                compute_types: vec![
                    "q4_0".into(),
                    "q5_0".into(),
                    "q5_1".into(),
                    "q8_0".into(),
                    "f16".into(),
                ],
                kind: DeviceKind::Gpu,
                backend: Some("vulkan".to_string()),
                vram_total: Some(8 * 1024 * 1024 * 1024),
                vram_free: Some(6 * 1024 * 1024 * 1024),
            },
        ],
        threads: 6,
        jobs: vec![Job {
            id: "mock-job-1".to_string(),
            request_id: None,
            display_name: Some("reuniao-produto.wav".to_string()),
            engine: None,
            usage: None,
            microphone: false,
            file: AudioFile {
                id: "mock-file-0".to_string(),
                name: "reuniao-produto.wav".to_string(),
                path: "/tmp/reuniao-produto.wav".to_string(),
            },
            options: Options::default(),
            segments: vec![Segment {
                timing: None,
                start: 0.0,
                end: 4.2,
                text: "Bem-vindo ao Voztra 2.0 nativo em Rust e GPUI.".to_string(),
                words: Vec::new(),
            }],
            status: JobStatus::Complete,
            created_at: "2026-12-19T00:00:00Z".to_string(),
            message: None,
            post_process_mode: None,
            post_processed_text: None,
        }],
        error: None,
    }
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            snapshot: default_mock_snapshot(),
            updates: UpdateState {
                version: env!("CARGO_PKG_VERSION").to_string(),
                mode: UpdateMode::Development,
                data_path: String::new(),
                automatic: false,
                status: UpdateStatus::Idle,
                available_version: None,
                percent: None,
                message: None,
                checked_at: None,
            },
            last_settings: None,
            imported_paths: Vec::new(),
            exported_jobs: Vec::new(),
            answered_confirmations: Vec::new(),
            switched_engines: Vec::new(),
            subscribers: Vec::new(),
        }
    }
}

/// Helper to build a minimal empty [`Snapshot`] for focused unit tests.
pub fn empty_snapshot() -> Snapshot {
    Snapshot {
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
        cpu_name: String::new(),
        total_ram: 0,
        ready: false,
        devices: Vec::new(),
        threads: 4,
        jobs: Vec::new(),
        error: None,
    }
}
