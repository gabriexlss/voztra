//! Central `VoztraCore` orchestrator managing storage, worker supervision, job queue,
//! telemetry, microphone streaming, engine profiles, confirmations, settings, and updates.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use chrono::Utc;
use serde_json::Value;
use tokio::sync::{Mutex, Notify, RwLock, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};
use uuid::Uuid;
use voztra_audio::{
    AudioInputDevice, MicCaptureConfig, MicrophoneCapture, list_input_devices as audio_list_inputs,
};
use voztra_i18n::{I18n, LocaleInfo, LocaleLoadReport};
use voztra_protocol::{
    ApiUsageRecord, AudioFile, BenchmarkResult, ConfirmationRequest, Device, EngineProfile,
    EngineState, EngineTest, Job, JobStatus, ModelEntry, ModelId, ModelQuantization, ModelState,
    Observation, Options, RemoteModel, Segment, Snapshot, TranscriptionRequest, UpdateCommand,
    UpdateState, WorkerCommand, WorkerEvent, WorkerMode,
};
use voztra_storage::{
    AppSettings, DataPaths, ExportFormat, HistorySearchHit, HistoryStore, InstanceLock,
    ObservationStore, ProfileStore, SecretBackend, SettingsStore, ensure_writable, export_to_file,
    resolve_data_paths,
};
use voztra_telemetry::TelemetryCollector;

use crate::error::{CoreError, Result};
use crate::events::{BackendEvent, RenameKind};
use crate::updater::{NativeUpdater, UpdateConfig};
use crate::worker::{
    WORKER_CANCEL_TIMEOUT, WORKER_STARTUP_TIMEOUT, WorkerConfig, WorkerEventEnvelope,
    WorkerManager,
};

const WHISPER_ENGINE_ID: &str = "whisper";
const EVENT_CHANNEL_CAPACITY: usize = 256;
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_LOAD_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
const DEFAULT_BENCHMARK_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_TELEMETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Configuration options for booting [`VoztraCore`].
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub data_dir: Option<PathBuf>,
    pub worker_executable: Option<PathBuf>,
    pub use_instance_lock: bool,
    pub start_worker_on_boot: bool,
    pub enable_telemetry_loop: bool,
    pub telemetry_interval: Duration,
    pub startup_timeout: Duration,
    pub cancel_timeout: Duration,
    pub updater_manifest_url: Option<String>,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            data_dir: None,
            worker_executable: None,
            use_instance_lock: true,
            start_worker_on_boot: true,
            enable_telemetry_loop: true,
            telemetry_interval: DEFAULT_TELEMETRY_INTERVAL,
            startup_timeout: WORKER_STARTUP_TIMEOUT,
            cancel_timeout: WORKER_CANCEL_TIMEOUT,
            updater_manifest_url: None,
        }
    }
}

/// Tracks peak worker/app RAM while a Whisper model is loaded.
#[derive(Debug, Default)]
pub struct PeakTracker {
    options: Option<Options>,
    peak_ram: u64,
    last_ram: u64,
    dirty: bool,
}

impl PeakTracker {
    pub fn start(&mut self, options: Options) {
        self.options = Some(options);
        self.peak_ram = 0;
        self.last_ram = 0;
        self.dirty = false;
    }

    pub fn record_sample(&mut self, ram_bytes: u64) {
        if self.options.is_none() || ram_bytes == 0 {
            return;
        }
        self.peak_ram = self.peak_ram.max(ram_bytes);
        self.last_ram = ram_bytes;
        self.dirty = true;
    }

    /// Takes a dirty peak observation for atomic persistence, retaining tracking for the loaded model.
    pub fn take_observation(&mut self, date: String) -> Option<Observation> {
        if !self.dirty {
            return None;
        }
        let opts = self.options.as_ref()?;
        self.dirty = false;
        Some(Observation {
            model: opts.model.clone(),
            device: opts.device.clone(),
            compute_type: opts.compute_type.clone(),
            peak_ram: self.peak_ram,
            last_ram: self.last_ram,
            date,
            benchmark: None,
        })
    }

    /// Stops tracking and returns any unsaved peak observation.
    pub fn stop(&mut self, date: String) -> Option<Observation> {
        let obs = self.take_observation(date);
        self.options = None;
        self.peak_ram = 0;
        self.last_ram = 0;
        self.dirty = false;
        obs
    }
}

struct RuntimeState {
    active_job_id: Option<String>,
    model_state: ModelState,
    loaded: Option<Options>,
    operation: Option<String>,
    operation_id: Option<String>,
    operation_model: Option<String>,
    models: Vec<ModelEntry>,
    devices: Vec<Device>,
    cpu_name: String,
    total_ram: u64,
    threads: u32,
    ready: bool,
    error: Option<String>,
    current_mode: Option<WorkerMode>,
    imported_files: HashMap<String, AudioFile>,
    queue: VecDeque<String>,
    mic_active: bool,
    active_mic_job_id: Option<String>,
    confirmations: HashMap<String, oneshot::Sender<bool>>,
    cancelling: bool,
}

impl RuntimeState {
    fn new(cpu_name: String, total_ram: u64, threads: u32) -> Self {
        Self {
            active_job_id: None,
            model_state: ModelState::Unloaded,
            loaded: None,
            operation: None,
            operation_id: None,
            operation_model: None,
            models: Vec::new(),
            devices: Vec::new(),
            cpu_name,
            total_ram,
            threads,
            ready: false,
            error: None,
            current_mode: None,
            imported_files: HashMap::new(),
            queue: VecDeque::new(),
            mic_active: false,
            active_mic_job_id: None,
            confirmations: HashMap::new(),
            cancelling: false,
        }
    }

    fn is_busy(&self) -> bool {
        self.active_job_id.is_some()
            || self.operation.is_some()
            || self.mic_active
            || matches!(self.model_state, ModelState::Loading | ModelState::Unloading)
    }

    fn reset_worker_state(&mut self) {
        self.ready = false;
        self.devices.clear();
        self.models.clear();
        self.loaded = None;
        self.model_state = ModelState::Unloaded;
        self.current_mode = None;
        self.operation = None;
        self.operation_id = None;
        self.operation_model = None;
    }
}

struct ActiveMicSession {
    job_id: String,
    capture: Option<MicrophoneCapture>,
    forward_task: Option<JoinHandle<()>>,
}

struct CoreInner {
    paths: DataPaths,
    _instance_lock: Option<InstanceLock>,
    history: StdMutex<HistoryStore>,
    observations: StdMutex<ObservationStore>,
    settings: StdMutex<SettingsStore>,
    profiles: StdMutex<ProfileStore>,
    i18n: StdMutex<I18n>,
    telemetry: StdMutex<TelemetryCollector>,
    peak: StdMutex<PeakTracker>,
    worker: Mutex<WorkerManager>,
    updater: Mutex<NativeUpdater>,
    state: RwLock<RuntimeState>,
    mic: Mutex<Option<ActiveMicSession>>,
    event_tx: broadcast::Sender<BackendEvent>,
    job_done_notify: Notify,
    shutdown_flag: AtomicBool,
    cancel_timeout: Duration,
    telemetry_task: Mutex<Option<JoinHandle<()>>>,
    worker_event_task: Mutex<Option<JoinHandle<()>>>,
}

/// Cloneable application coordinator powering the desktop UI and headless tests.
#[derive(Clone)]
pub struct VoztraCore {
    inner: Arc<CoreInner>,
}

impl VoztraCore {
    /// Boots `VoztraCore` using the OS keyring for API secrets.
    pub async fn boot(config: CoreConfig) -> Result<Self> {
        let paths = resolve_paths(&config);
        ensure_writable(&paths.root)?;
        let profiles = ProfileStore::open_with_keyring(paths.engines_file())?;
        Self::boot_inner(config, paths, profiles).await
    }

    /// Boots `VoztraCore` with a custom [`SecretBackend`] (used in tests and headless runs).
    pub async fn boot_with_secrets(
        config: CoreConfig,
        secrets: Box<dyn SecretBackend>,
    ) -> Result<Self> {
        let paths = resolve_paths(&config);
        ensure_writable(&paths.root)?;
        let profiles = ProfileStore::open(paths.engines_file(), secrets)?;
        Self::boot_inner(config, paths, profiles).await
    }

    async fn boot_inner(
        config: CoreConfig,
        paths: DataPaths,
        profiles: ProfileStore,
    ) -> Result<Self> {
        let instance_lock = if config.use_instance_lock {
            Some(InstanceLock::acquire(&paths.root)?)
        } else {
            None
        };

        let legacy_dirs = paths.legacy_dirs();
        let history = HistoryStore::open_with_legacy(&paths.root, &legacy_dirs)?;
        let observations = ObservationStore::open(paths.observations_file())?;
        let settings = SettingsStore::open(paths.settings_file())?;

        let mut i18n = I18n::with_locales_dir(&paths.locales_dir());
        let _ = i18n.set_locale(&settings.settings().locale);

        let collector = TelemetryCollector::new();
        let cpu_name = collector.cpu_name();
        let total_ram = collector.total_ram();
        let threads = collector.logical_cores() as u32;

        let executable = match config.worker_executable.clone() {
            Some(p) => p,
            None => std::env::current_exe()?,
        };
        let worker_cfg = WorkerConfig {
            executable,
            data_dir: Some(paths.root.clone()),
            startup_timeout: config.startup_timeout,
            cancel_timeout: config.cancel_timeout,
        };

        let (worker_ev_tx, worker_ev_rx) = mpsc::unbounded_channel();
        let worker = WorkerManager::new(worker_cfg, worker_ev_tx);

        let mut update_cfg = UpdateConfig::default_for(
            paths.root.join("updates"),
            paths.root.to_string_lossy().into_owned(),
        );
        if let Some(url) = config.updater_manifest_url.clone() {
            update_cfg.manifest_url = url;
        }
        let updater = NativeUpdater::new(update_cfg)?;

        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);

        let core = Self {
            inner: Arc::new(CoreInner {
                paths,
                _instance_lock: instance_lock,
                history: StdMutex::new(history),
                observations: StdMutex::new(observations),
                settings: StdMutex::new(settings),
                profiles: StdMutex::new(profiles),
                i18n: StdMutex::new(i18n),
                telemetry: StdMutex::new(collector),
                peak: StdMutex::new(PeakTracker::default()),
                worker: Mutex::new(worker),
                updater: Mutex::new(updater),
                state: RwLock::new(RuntimeState::new(cpu_name, total_ram, threads)),
                mic: Mutex::new(None),
                event_tx,
                job_done_notify: Notify::new(),
                shutdown_flag: AtomicBool::new(false),
                cancel_timeout: config.cancel_timeout,
                telemetry_task: Mutex::new(None),
                worker_event_task: Mutex::new(None),
            }),
        };

        // Start worker event consumer task.
        let event_core = core.clone();
        let event_handle = tokio::spawn(async move {
            event_core.run_worker_event_loop(worker_ev_rx).await;
        });
        *core.inner.worker_event_task.lock().await = Some(event_handle);

        // Optionally start active worker on boot.
        if config.start_worker_on_boot {
            let mode = core.active_worker_mode();
            if let Err(err) = core.start_worker(mode).await {
                warn!("failed to start initial worker ({}): {err}", mode.as_str());
                let mut st = core.inner.state.write().await;
                st.error = Some(err.to_string());
                st.ready = false;
            }
        }

        // Start 1s background telemetry loop.
        if config.enable_telemetry_loop {
            let tel_core = core.clone();
            let interval = config.telemetry_interval;
            let tel_handle = tokio::spawn(async move {
                tel_core.run_telemetry_loop(interval).await;
            });
            *core.inner.telemetry_task.lock().await = Some(tel_handle);
        }

        core.emit_snapshot().await;
        Ok(core)
    }

    pub fn paths(&self) -> &DataPaths {
        &self.inner.paths
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.inner.event_tx.subscribe()
    }

    fn broadcast(&self, event: BackendEvent) {
        let _ = self.inner.event_tx.send(event);
    }

    fn active_worker_mode(&self) -> WorkerMode {
        let profiles = self.inner.profiles.lock().expect("profiles poisoned");
        if profiles.active_id() == WHISPER_ENGINE_ID {
            WorkerMode::Whisper
        } else {
            WorkerMode::Api
        }
    }

    /// Builds a secret-free [`Snapshot`] combining persisted history, profiles, and runtime state.
    pub async fn snapshot(&self) -> Snapshot {
        let stored = self
            .inner
            .history
            .lock()
            .expect("history poisoned")
            .load_all()
            .unwrap_or(voztra_storage::StoredHistory {
                requests: Vec::new(),
                jobs: Vec::new(),
            });
        let observations = self
            .inner
            .observations
            .lock()
            .expect("observations poisoned")
            .observations()
            .to_vec();
        let engines: EngineState = self
            .inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .snapshot();
        let st = self.inner.state.read().await;

        Snapshot {
            engines: Some(engines),
            requests: stored.requests,
            active_job_id: st.active_job_id.clone(),
            model_state: st.model_state,
            loaded: st.loaded.clone(),
            operation: st.operation.clone(),
            operation_id: st.operation_id.clone(),
            operation_model: st.operation_model.clone(),
            models: st.models.clone(),
            observations,
            cpu_name: st.cpu_name.clone(),
            total_ram: st.total_ram,
            ready: st.ready,
            devices: st.devices.clone(),
            threads: st.threads,
            jobs: stored.jobs,
            error: st.error.clone(),
        }
    }

    pub async fn emit_snapshot(&self) {
        let snap = self.snapshot().await;
        self.broadcast(BackendEvent::Snapshot(snap));
    }

    /// Spawns (or restarts) the isolated worker process in `mode` and applies its `Ready` state.
    pub async fn start_worker(&self, mode: WorkerMode) -> Result<()> {
        let ready = {
            let mut worker = self.inner.worker.lock().await;
            worker.spawn(mode).await?
        };
        let worker_pid = self.inner.worker.lock().await.current_pid();
        self.inner
            .telemetry
            .lock()
            .expect("telemetry poisoned")
            .set_core_pid(worker_pid);

        if let WorkerEvent::Ready {
            devices,
            threads,
            cpu_name,
            total_ram,
            models,
            ..
        } = ready
        {
            let mut st = self.inner.state.write().await;
            st.ready = true;
            st.error = None;
            st.current_mode = Some(mode);
            st.devices = devices;
            st.models = models;
            if threads > 0 {
                st.threads = threads;
            }
            if !cpu_name.is_empty() {
                st.cpu_name = cpu_name;
            }
            if total_ram > 0 {
                st.total_ram = total_ram;
            }
        }
        self.emit_snapshot().await;
        Ok(())
    }

    /// Switches active engine between `"whisper"` and a remote profile.
    ///
    /// Blocks while busy, discards temporary drafts of the previous engine, kills the
    /// previous worker before starting the destination, and resets hardware/model state.
    pub async fn switch_engine(&self, target_id: &str) -> Result<Snapshot> {
        {
            let st = self.inner.state.read().await;
            if st.is_busy() {
                return Err(CoreError::Busy(
                    "Cannot switch engines while an operation or job is active".into(),
                ));
            }
        }

        let target_mode = if target_id == WHISPER_ENGINE_ID {
            WorkerMode::Whisper
        } else {
            // Verify profile exists before killing current worker.
            let _ = self
                .inner
                .profiles
                .lock()
                .expect("profiles poisoned")
                .get(target_id)?;
            WorkerMode::Api
        };

        // Flush any unsaved peak RAM observation before killing the old worker.
        self.flush_peak_observation(true);

        // Discard temporary draft of previous engine when switching away.
        let prev_active = {
            let mut profiles = self.inner.profiles.lock().expect("profiles poisoned");
            let prev = profiles.active_id().to_string();
            profiles.set_active(target_id)?;
            if prev != target_id && prev != WHISPER_ENGINE_ID {
                profiles.discard_draft(&prev);
            }
            prev
        };
        info!(from = %prev_active, to = %target_id, mode = %target_mode.as_str(), "switching engine");

        // Kill previous worker before resetting state and starting the target worker.
        {
            let mut worker = self.inner.worker.lock().await;
            worker.kill().await;
        }
        self.inner
            .telemetry
            .lock()
            .expect("telemetry poisoned")
            .set_core_pid(None);

        {
            let mut st = self.inner.state.write().await;
            st.reset_worker_state();
            st.error = None;
        }
        self.emit_snapshot().await;

        self.start_worker(target_mode).await?;
        Ok(self.snapshot().await)
    }

    // -----------------------------------------------------------------------
    // Local Whisper Model Lifecycle (manual load/unload only)
    // -----------------------------------------------------------------------

    /// Manually loads a local GGML model. Never auto-downloads or auto-loads on transcribe.
    pub async fn load_model(&self, options: Options) -> Result<Options> {
        {
            let mut st = self.inner.state.write().await;
            if st.current_mode != Some(WorkerMode::Whisper) || !st.ready {
                return Err(CoreError::Validation(
                    "Local Whisper engine is not active or ready".into(),
                ));
            }
            if st.model_state == ModelState::Loaded {
                return Err(CoreError::ModelAlreadyLoaded);
            }
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
            st.model_state = ModelState::Loading;
            st.operation = Some("load".into());
            st.operation_model = Some(options.model.as_str().to_string());
            st.error = None;
        }
        self.emit_snapshot().await;

        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Load {
                        request_id: None,
                        generation: None,
                        options: options.clone(),
                    },
                    DEFAULT_LOAD_TIMEOUT,
                )
                .await
        };

        match resp {
            Ok(WorkerEvent::Response {
                ok: true, result, ..
            }) => {
                let loaded_opts: Options = result
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or(options);
                self.inner
                    .peak
                    .lock()
                    .expect("peak poisoned")
                    .start(loaded_opts.clone());
                {
                    let mut st = self.inner.state.write().await;
                    st.model_state = ModelState::Loaded;
                    st.loaded = Some(loaded_opts.clone());
                    st.operation = None;
                    st.operation_id = None;
                    st.operation_model = None;
                }
                self.emit_snapshot().await;
                Ok(loaded_opts)
            }
            Ok(WorkerEvent::Response {
                ok: false, message, ..
            }) => {
                let msg = message.unwrap_or_else(|| "Model load failed".into());
                self.clear_failed_load(&msg).await;
                Err(CoreError::WorkerRejected(msg))
            }
            Ok(_) => {
                let msg = "Unexpected worker response to load command".to_string();
                self.clear_failed_load(&msg).await;
                Err(CoreError::WorkerRejected(msg))
            }
            Err(err) => {
                self.clear_failed_load(&err.to_string()).await;
                Err(err)
            }
        }
    }

    async fn clear_failed_load(&self, message: &str) {
        let mut st = self.inner.state.write().await;
        st.model_state = ModelState::Unloaded;
        st.loaded = None;
        st.operation = None;
        st.operation_id = None;
        st.operation_model = None;
        st.error = Some(message.to_string());
        drop(st);
        self.emit_snapshot().await;
    }

    /// Manually unloads the current Whisper model by killing & respawning a clean worker
    /// to guarantee 100% RAM/VRAM release.
    pub async fn unload_model(&self) -> Result<()> {
        {
            let mut st = self.inner.state.write().await;
            if st.current_mode != Some(WorkerMode::Whisper) {
                return Err(CoreError::Validation(
                    "Local Whisper engine is not active".into(),
                ));
            }
            if st.active_job_id.is_some() || st.mic_active {
                return Err(CoreError::Busy(
                    "Cancel the active transcription before unloading the model".into(),
                ));
            }
            st.model_state = ModelState::Unloading;
            st.operation = Some("unload".into());
        }
        self.emit_snapshot().await;

        self.flush_peak_observation(true);

        let respawn_result = {
            let mut worker = self.inner.worker.lock().await;
            worker.kill_and_respawn(WorkerMode::Whisper).await
        };

        match respawn_result {
            Ok(WorkerEvent::Ready {
                devices,
                threads,
                cpu_name,
                total_ram,
                models,
                ..
            }) => {
                let worker_pid = self.inner.worker.lock().await.current_pid();
                self.inner
                    .telemetry
                    .lock()
                    .expect("telemetry poisoned")
                    .set_core_pid(worker_pid);

                let mut st = self.inner.state.write().await;
                st.ready = true;
                st.model_state = ModelState::Unloaded;
                st.loaded = None;
                st.operation = None;
                st.operation_id = None;
                st.operation_model = None;
                st.devices = devices;
                st.models = models;
                if threads > 0 {
                    st.threads = threads;
                }
                if !cpu_name.is_empty() {
                    st.cpu_name = cpu_name;
                }
                if total_ram > 0 {
                    st.total_ram = total_ram;
                }
                st.error = None;
                drop(st);
                self.emit_snapshot().await;
                Ok(())
            }
            Ok(_) => {
                let mut st = self.inner.state.write().await;
                st.reset_worker_state();
                st.error = Some("Unexpected event after worker respawn".into());
                drop(st);
                self.emit_snapshot().await;
                Err(CoreError::WorkerCrashed("unexpected ready event".into()))
            }
            Err(err) => {
                let mut st = self.inner.state.write().await;
                st.reset_worker_state();
                st.error = Some(err.to_string());
                drop(st);
                self.emit_snapshot().await;
                Err(err)
            }
        }
    }

    pub async fn refresh_catalog(&self) -> Result<Vec<ModelEntry>> {
        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Catalog {
                        request_id: None,
                        generation: None,
                    },
                    DEFAULT_RPC_TIMEOUT,
                )
                .await?
        };
        match resp {
            WorkerEvent::Response {
                ok: true, result, ..
            } => {
                let models: Vec<ModelEntry> = result
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                self.inner.state.write().await.models = models.clone();
                self.emit_snapshot().await;
                Ok(models)
            }
            WorkerEvent::Response {
                ok: false, message, ..
            } => Err(CoreError::WorkerRejected(
                message.unwrap_or_else(|| "Catalog query failed".into()),
            )),
            _ => Err(CoreError::WorkerRejected(
                "Unexpected response to catalog command".into(),
            )),
        }
    }

    pub async fn model_metadata(
        &self,
        model: ModelId,
        quantization: Option<ModelQuantization>,
    ) -> Result<Value> {
        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Metadata {
                        request_id: None,
                        generation: None,
                        model,
                        quantization,
                    },
                    DEFAULT_RPC_TIMEOUT,
                )
                .await?
        };
        unwrap_ok_response(resp, "Metadata query failed")
    }

    pub async fn download_model(
        &self,
        model: ModelId,
        quantization: Option<ModelQuantization>,
    ) -> Result<Value> {
        let op_id = Uuid::new_v4().to_string();
        {
            let mut st = self.inner.state.write().await;
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
            st.operation = Some("download".into());
            st.operation_id = Some(op_id.clone());
            st.operation_model = Some(model.as_str().to_string());
        }
        self.emit_snapshot().await;

        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Download {
                        request_id: Some(op_id),
                        generation: None,
                        model,
                        quantization,
                    },
                    DEFAULT_DOWNLOAD_TIMEOUT,
                )
                .await
        };

        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
        }
        let val = unwrap_ok_response(resp?, "Model download failed")?;
        let _ = self.refresh_catalog().await;
        Ok(val)
    }

    pub async fn delete_model(
        &self,
        model: ModelId,
        quantization: Option<ModelQuantization>,
    ) -> Result<Value> {
        {
            let st = self.inner.state.read().await;
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
            if let Some(loaded) = &st.loaded
                && loaded.model == model
                && (quantization.is_none() || loaded.quantization == quantization)
            {
                return Err(CoreError::Busy(
                    "Unload the model before deleting it".into(),
                ));
            }
        }
        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Delete {
                        request_id: None,
                        generation: None,
                        model,
                        quantization,
                    },
                    DEFAULT_RPC_TIMEOUT,
                )
                .await?
        };
        let val = unwrap_ok_response(resp, "Model delete failed")?;
        let _ = self.refresh_catalog().await;
        Ok(val)
    }

    pub async fn run_benchmark(&self) -> Result<BenchmarkResult> {
        {
            let mut st = self.inner.state.write().await;
            if st.model_state != ModelState::Loaded {
                return Err(CoreError::ModelNotLoaded);
            }
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
            st.operation = Some("benchmark".into());
            st.operation_model = st.loaded.as_ref().map(|l| l.model.as_str().to_string());
        }
        self.emit_snapshot().await;

        let resp = {
            let worker = self.inner.worker.lock().await;
            worker
                .request(
                    WorkerCommand::Benchmark {
                        request_id: None,
                        generation: None,
                    },
                    DEFAULT_BENCHMARK_TIMEOUT,
                )
                .await
        };

        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
        }
        let value = unwrap_ok_response(resp?, "Benchmark failed")?;
        let result: BenchmarkResult = serde_json::from_value(value)?;
        self.inner
            .observations
            .lock()
            .expect("observations poisoned")
            .record_benchmark(result.clone(), Utc::now().to_rfc3339())?;
        self.emit_snapshot().await;
        Ok(result)
    }

    // -----------------------------------------------------------------------
    // Queue, Requests, History & Cancellation
    // -----------------------------------------------------------------------

    /// Validates and registers local audio file paths for transcription.
    pub async fn import_paths(&self, paths: Vec<PathBuf>) -> Result<Vec<AudioFile>> {
        if paths.is_empty() {
            return Err(CoreError::Validation("No audio paths provided".into()));
        }
        let mut files = Vec::with_capacity(paths.len());
        for path in &paths {
            if !path.is_file() {
                return Err(CoreError::Validation(format!(
                    "Audio file does not exist: {}",
                    path.display()
                )));
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            files.push(AudioFile {
                id: Uuid::new_v4().to_string(),
                name,
                path: path.to_string_lossy().into_owned(),
            });
        }
        let mut st = self.inner.state.write().await;
        for f in &files {
            st.imported_files.insert(f.id.clone(), f.clone());
        }
        Ok(files)
    }

    /// Validates and enqueues a batch of previously imported `file_ids`.
    pub async fn start_request_by_ids(
        &self,
        file_ids: Vec<String>,
        options: Options,
    ) -> Result<TranscriptionRequest> {
        let files = {
            let st = self.inner.state.read().await;
            let mut out = Vec::with_capacity(file_ids.len());
            for id in &file_ids {
                let file = st
                    .imported_files
                    .get(id)
                    .cloned()
                    .ok_or_else(|| CoreError::NotFound(format!("Imported file '{id}'")))?;
                out.push(file);
            }
            out
        };
        self.start_request(files, options).await
    }

    /// Validates the entire batch BEFORE writing to SQLite, creates a `TranscriptionRequest`
    /// with queued `Job`s, and triggers `pump_queue`.
    pub async fn start_request(
        &self,
        files: Vec<AudioFile>,
        options: Options,
    ) -> Result<TranscriptionRequest> {
        if files.is_empty() {
            return Err(CoreError::Validation(
                "At least one audio file is required".into(),
            ));
        }

        // Validate every single file before mutating SQLite.
        for file in &files {
            let path = Path::new(&file.path);
            if file.path.trim().is_empty() || !path.is_file() {
                return Err(CoreError::Validation(format!(
                    "Audio file not found: {}",
                    file.path
                )));
            }
        }

        // Validate active engine readiness (never auto-loads Whisper!).
        let active_id = self
            .inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .active_id()
            .to_string();
        let active_profile = if active_id == WHISPER_ENGINE_ID {
            let st = self.inner.state.read().await;
            if !st.ready || st.current_mode != Some(WorkerMode::Whisper) {
                return Err(CoreError::Validation(
                    "Local Whisper engine is not ready".into(),
                ));
            }
            if st.model_state != ModelState::Loaded || st.loaded.is_none() {
                return Err(CoreError::ModelNotLoaded);
            }
            None
        } else {
            let st = self.inner.state.read().await;
            if !st.ready || st.current_mode != Some(WorkerMode::Api) {
                return Err(CoreError::Validation(
                    "Remote API worker is not ready".into(),
                ));
            }
            drop(st);
            let (profile, _key) = self
                .inner
                .profiles
                .lock()
                .expect("profiles poisoned")
                .credentials(&active_id)?;
            Some(profile)
        };

        let request_id = Uuid::new_v4().to_string();
        let created_at = Utc::now().to_rfc3339();
        let title = if files.len() == 1 {
            files[0].name.clone()
        } else {
            format!("{} (+{})", files[0].name, files.len() - 1)
        };

        let mut job_ids = Vec::with_capacity(files.len());
        let mut jobs = Vec::with_capacity(files.len());
        for file in files {
            let job_id = Uuid::new_v4().to_string();
            job_ids.push(job_id.clone());
            jobs.push(Job {
                id: job_id,
                request_id: Some(request_id.clone()),
                display_name: Some(file.name.clone()),
                engine: active_profile.clone(),
                usage: None,
                microphone: false,
                file,
                options: options.clone(),
                segments: Vec::new(),
                status: JobStatus::Queued,
                created_at: created_at.clone(),
                message: None,
                post_process_mode: None,
                post_processed_text: None,
            });
        }

        let request = TranscriptionRequest {
            id: request_id,
            title,
            created_at,
            job_ids: job_ids.clone(),
        };

        // Persist atomically in SQLite only after all validations passed.
        {
            let mut history = self.inner.history.lock().expect("history poisoned");
            history.upsert_request(&request)?;
            for job in &jobs {
                history.upsert_job(job)?;
            }
        }

        {
            let mut st = self.inner.state.write().await;
            for id in job_ids {
                st.queue.push_back(id);
            }
        }
        self.emit_snapshot().await;

        let _ = self.pump_queue().await;
        Ok(request)
    }

    /// Starts the next queued job if the worker is ready, idle, and (for Whisper) loaded.
    pub async fn pump_queue(&self) -> Result<Option<String>> {
        let (job_id, mode) = {
            let mut st = self.inner.state.write().await;
            if st.active_job_id.is_some()
                || st.mic_active
                || st.operation.is_some()
                || st.cancelling
                || !st.ready
            {
                return Ok(None);
            }
            let Some(mode) = st.current_mode else {
                return Ok(None);
            };
            if mode == WorkerMode::Whisper && st.model_state != ModelState::Loaded {
                return Ok(None);
            }
            let Some(next_id) = st.queue.pop_front() else {
                return Ok(None);
            };
            st.active_job_id = Some(next_id.clone());
            (next_id, mode)
        };

        let job = {
            let history = self.inner.history.lock().expect("history poisoned");
            history.get_job(&job_id)?
        };
        let Some(job) = job else {
            self.inner.state.write().await.active_job_id = None;
            return Ok(None);
        };

        let cmd = match mode {
            WorkerMode::Whisper => WorkerCommand::Start {
                request_id: None,
                generation: None,
                job_id: job.id.clone(),
                audio_path: Some(job.file.path.clone()),
                options: Some(job.options.clone()),
                profile: None,
                api_key: None,
                microphone: false,
            },
            WorkerMode::Api => {
                let profile_id = job
                    .engine
                    .as_ref()
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| {
                        self.inner
                            .profiles
                            .lock()
                            .expect("profiles poisoned")
                            .active_id()
                            .to_string()
                    });
                let creds = self
                    .inner
                    .profiles
                    .lock()
                    .expect("profiles poisoned")
                    .credentials(&profile_id);
                let (profile, api_key) = match creds {
                    Ok(c) => c,
                    Err(err) => {
                        let _ = self
                            .inner
                            .history
                            .lock()
                            .expect("history poisoned")
                            .set_job_status(
                                &job.id,
                                JobStatus::Error,
                                Some(&err.to_string()),
                            );
                        self.inner.state.write().await.active_job_id = None;
                        self.emit_snapshot().await;
                        return Err(err.into());
                    }
                };
                WorkerCommand::Start {
                    request_id: None,
                    generation: None,
                    job_id: job.id.clone(),
                    audio_path: Some(job.file.path.clone()),
                    options: Some(job.options.clone()),
                    profile: Some(profile),
                    api_key: Some(api_key),
                    microphone: false,
                }
            }
        };

        {
            let history = self.inner.history.lock().expect("history poisoned");
            history.set_job_status(&job.id, JobStatus::Running, None)?;
        }

        let send_res = {
            let worker = self.inner.worker.lock().await;
            worker.send(cmd)
        };
        if let Err(err) = send_res {
            let _ = self
                .inner
                .history
                .lock()
                .expect("history poisoned")
                .set_job_status(&job.id, JobStatus::Error, Some(&err.to_string()));
            self.inner.state.write().await.active_job_id = None;
            self.emit_snapshot().await;
            return Err(err);
        }

        self.emit_snapshot().await;
        Ok(Some(job.id))
    }

    pub async fn rename(&self, kind: RenameKind, id: &str, title: &str) -> Result<()> {
        {
            let mut history = self.inner.history.lock().expect("history poisoned");
            match kind {
                RenameKind::Request => history.rename_request(id, title)?,
                RenameKind::Job => history.rename_job(id, title)?,
            }
        }
        self.emit_snapshot().await;
        Ok(())
    }

    pub async fn delete_job(&self, job_id: &str) -> Result<()> {
        {
            let st = self.inner.state.read().await;
            if st.active_job_id.as_deref() == Some(job_id) {
                return Err(CoreError::Busy("Cannot delete a running job".into()));
            }
        }
        {
            let mut st = self.inner.state.write().await;
            st.queue.retain(|id| id != job_id);
        }
        self.inner
            .history
            .lock()
            .expect("history poisoned")
            .delete_job(job_id)?;
        self.emit_snapshot().await;
        Ok(())
    }

    pub async fn delete_request(&self, request_id: &str) -> Result<()> {
        let req_jobs = self
            .inner
            .history
            .lock()
            .expect("history poisoned")
            .get_request(request_id)?
            .map(|r| r.job_ids)
            .unwrap_or_default();
        {
            let st = self.inner.state.read().await;
            if let Some(active) = &st.active_job_id
                && req_jobs.contains(active)
            {
                return Err(CoreError::Busy(
                    "Cannot delete a request containing a running job".into(),
                ));
            }
        }
        {
            let mut st = self.inner.state.write().await;
            st.queue.retain(|id| !req_jobs.contains(id));
        }
        self.inner
            .history
            .lock()
            .expect("history poisoned")
            .delete_request(request_id)?;
        self.emit_snapshot().await;
        Ok(())
    }

    pub fn search_history(&self, query: &str) -> Result<Vec<HistorySearchHit>> {
        let hits = self
            .inner
            .history
            .lock()
            .expect("history poisoned")
            .search_history(query)?;
        Ok(hits)
    }

    /// Cancels all queued jobs immediately, sends cooperative `Cancel` to the worker,
    /// and enforces a 2s forced kill & restart fallback if the worker does not stop in time.
    pub async fn cancel(&self) -> Result<()> {
        let (active_job, queued_jobs, mode) = {
            let mut st = self.inner.state.write().await;
            st.cancelling = true;
            let queued: Vec<String> = st.queue.drain(..).collect();
            (st.active_job_id.clone(), queued, st.current_mode)
        };

        // Mark all queued jobs as cancelled immediately.
        if !queued_jobs.is_empty() {
            let history = self.inner.history.lock().expect("history poisoned");
            for id in &queued_jobs {
                let _ = history.set_job_status(id, JobStatus::Cancelled, Some("Cancelado"));
                self.broadcast(BackendEvent::JobCancelled { job_id: id.clone() });
            }
        }

        // Stop active microphone capture if recording.
        if self.inner.mic.lock().await.is_some() {
            self.abort_microphone().await;
        }

        if let Some(job_id) = active_job {
            let notified = self.inner.job_done_notify.notified();
            {
                let worker = self.inner.worker.lock().await;
                let _ = worker.send(WorkerCommand::Cancel {
                    request_id: None,
                    generation: None,
                    job_id: Some(job_id.clone()),
                });
            }

            let finished_in_time = tokio::time::timeout(self.inner.cancel_timeout, notified)
                .await
                .is_ok();

            if !finished_in_time {
                warn!(job_id = %job_id, "worker did not cancel within grace period; forcing kill & restart");
                {
                    let history = self.inner.history.lock().expect("history poisoned");
                    let _ = history.set_job_status(&job_id, JobStatus::Cancelled, Some("Cancelado"));
                }
                self.flush_peak_observation(true);
                if let Some(target_mode) = mode {
                    let respawn_res = {
                        let mut worker = self.inner.worker.lock().await;
                        worker.kill_and_respawn(target_mode).await
                    };
                    let mut st = self.inner.state.write().await;
                    st.active_job_id = None;
                    st.mic_active = false;
                    st.active_mic_job_id = None;
                    st.loaded = None;
                    st.model_state = ModelState::Unloaded;
                    if let Ok(WorkerEvent::Ready {
                        devices,
                        models,
                        threads,
                        cpu_name,
                        total_ram,
                        ..
                    }) = respawn_res
                    {
                        st.ready = true;
                        st.devices = devices;
                        st.models = models;
                        if threads > 0 {
                            st.threads = threads;
                        }
                        if !cpu_name.is_empty() {
                            st.cpu_name = cpu_name;
                        }
                        if total_ram > 0 {
                            st.total_ram = total_ram;
                        }
                    } else {
                        st.ready = false;
                    }
                }
                self.broadcast(BackendEvent::JobCancelled { job_id });
            }
        }

        self.inner.state.write().await.cancelling = false;
        self.emit_snapshot().await;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Live Microphone Streaming
    // -----------------------------------------------------------------------

    pub fn list_input_devices(&self) -> Vec<AudioInputDevice> {
        audio_list_inputs()
    }

    pub async fn start_microphone(
        &self,
        device_id: Option<String>,
        options: Options,
    ) -> Result<Job> {
        let mode = {
            let st = self.inner.state.read().await;
            if st.is_busy() {
                return Err(CoreError::Busy("Another job or operation is active".into()));
            }
            if !st.ready {
                return Err(CoreError::Validation("Active engine is not ready".into()));
            }
            let Some(mode) = st.current_mode else {
                return Err(CoreError::Validation("No active worker".into()));
            };
            if mode == WorkerMode::Whisper && st.model_state != ModelState::Loaded {
                return Err(CoreError::ModelNotLoaded);
            }
            mode
        };

        let (profile, api_key) = if mode == WorkerMode::Api {
            let active_id = self
                .inner
                .profiles
                .lock()
                .expect("profiles poisoned")
                .active_id()
                .to_string();
            let (p, k) = self
                .inner
                .profiles
                .lock()
                .expect("profiles poisoned")
                .credentials(&active_id)?;
            if !p.protocol.is_live() {
                return Err(CoreError::Validation(
                    "Selected remote engine does not support Live microphone streaming".into(),
                ));
            }
            (Some(p), Some(k))
        } else {
            (None, None)
        };

        let (capture, frame_rx) = MicrophoneCapture::start(MicCaptureConfig {
            device_id,
            ..MicCaptureConfig::default()
        })?;

        let now = Utc::now().to_rfc3339();
        let req_id = Uuid::new_v4().to_string();
        let job_id = Uuid::new_v4().to_string();
        let job = Job {
            id: job_id.clone(),
            request_id: Some(req_id.clone()),
            display_name: Some("Microfone ao vivo".into()),
            engine: profile.clone(),
            usage: None,
            microphone: true,
            file: AudioFile {
                id: format!("mic-{job_id}"),
                name: "Microfone ao vivo".into(),
                path: String::new(),
            },
            options: options.clone(),
            segments: Vec::new(),
            status: JobStatus::Running,
            created_at: now.clone(),
            message: None,
            post_process_mode: None,
            post_processed_text: None,
        };
        let request = TranscriptionRequest {
            id: req_id,
            title: "Microfone ao vivo".into(),
            created_at: now,
            job_ids: vec![job_id.clone()],
        };

        {
            let mut history = self.inner.history.lock().expect("history poisoned");
            history.upsert_request(&request)?;
            history.upsert_job(&job)?;
        }

        {
            let worker = self.inner.worker.lock().await;
            worker.send(WorkerCommand::Start {
                request_id: None,
                generation: None,
                job_id: job_id.clone(),
                audio_path: None,
                options: Some(options),
                profile,
                api_key,
                microphone: true,
            })?;
        }

        // Forward captured frames (PCM16 LE base64) to the active worker.
        let forward_core = self.clone();
        let forward_job_id = job_id.clone();
        let forward_task = tokio::task::spawn_blocking(move || {
            while let Ok(frame_res) = frame_rx.recv() {
                match frame_res {
                    Ok(frame) => {
                        let pcm_bytes = frame.to_pcm16_le();
                        if pcm_bytes.is_empty() {
                            continue;
                        }
                        let encoded = BASE64_STANDARD.encode(&pcm_bytes);
                        if let Ok(worker) = forward_core.inner.worker.try_lock() {
                            let _ = worker.send(WorkerCommand::LiveFrame {
                                request_id: None,
                                generation: None,
                                job_id: forward_job_id.clone(),
                                audio: encoded,
                            });
                        } else {
                            let worker = forward_core.inner.worker.blocking_lock();
                            let _ = worker.send(WorkerCommand::LiveFrame {
                                request_id: None,
                                generation: None,
                                job_id: forward_job_id.clone(),
                                audio: encoded,
                            });
                        }
                    }
                    Err(err) => {
                        warn!(job_id = %forward_job_id, "microphone frame error: {err}");
                        break;
                    }
                }
            }
        });

        *self.inner.mic.lock().await = Some(ActiveMicSession {
            job_id: job_id.clone(),
            capture: Some(capture),
            forward_task: Some(forward_task),
        });
        {
            let mut st = self.inner.state.write().await;
            st.mic_active = true;
            st.active_mic_job_id = Some(job_id.clone());
            st.active_job_id = Some(job_id);
        }
        self.emit_snapshot().await;
        Ok(job)
    }

    pub async fn finish_microphone(&self) -> Result<()> {
        let session = self.inner.mic.lock().await.take();
        let Some(mut session) = session else {
            return Ok(());
        };
        if let Some(capture) = session.capture.take() {
            let _ = tokio::task::spawn_blocking(move || capture.finish()).await;
        }
        if let Some(task) = session.forward_task.take() {
            let _ = task.await;
        }
        {
            let worker = self.inner.worker.lock().await;
            let _ = worker.send(WorkerCommand::LiveEnd {
                request_id: None,
                generation: None,
                job_id: session.job_id,
            });
        }
        {
            let mut st = self.inner.state.write().await;
            st.mic_active = false;
            st.active_mic_job_id = None;
        }
        self.emit_snapshot().await;
        Ok(())
    }

    async fn abort_microphone(&self) {
        let session = self.inner.mic.lock().await.take();
        if let Some(mut session) = session {
            if let Some(capture) = session.capture.take() {
                capture.cancel();
            }
            if let Some(task) = session.forward_task.take() {
                task.abort();
            }
        }
        let mut st = self.inner.state.write().await;
        st.mic_active = false;
        st.active_mic_job_id = None;
    }

    // -----------------------------------------------------------------------
    // Exporters (never overwrite job.segments while job is Running)
    // -----------------------------------------------------------------------

    pub fn export_job(
        &self,
        job_id: &str,
        format: ExportFormat,
        segments_override: Option<Vec<Segment>>,
        target_path: &Path,
    ) -> Result<()> {
        let (job, is_running) = {
            let history = self.inner.history.lock().expect("history poisoned");
            let job = history
                .get_job(job_id)?
                .ok_or_else(|| CoreError::NotFound(format!("Job '{job_id}'")))?;
            let running = job.status == JobStatus::Running;
            (job, running)
        };

        let segments = segments_override.as_deref().unwrap_or(&job.segments);
        export_to_file(segments, format, target_path)?;

        if let Some(edited) = segments_override
            && !is_running
        {
            let mut updated = job;
            updated.segments = edited;
            self.inner
                .history
                .lock()
                .expect("history poisoned")
                .upsert_job(&updated)?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Engine Profile Operations
    // -----------------------------------------------------------------------

    pub async fn save_engine(
        &self,
        profile: EngineProfile,
        api_key: Option<&str>,
        remember: bool,
    ) -> Result<EngineProfile> {
        let saved = self
            .inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .save(profile, api_key, remember, false)?;
        self.emit_snapshot().await;
        Ok(saved)
    }

    pub async fn apply_engine(
        &self,
        profile: EngineProfile,
        api_key: Option<&str>,
    ) -> Result<EngineProfile> {
        let draft = self
            .inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .save(profile, api_key, false, true)?;
        self.emit_snapshot().await;
        Ok(draft)
    }

    pub async fn discard_engine_draft(&self, id: &str) {
        self.inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .discard_draft(id);
        self.emit_snapshot().await;
    }

    pub async fn delete_engine(&self, id: &str) -> Result<()> {
        self.inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .delete(id)?;
        self.emit_snapshot().await;
        Ok(())
    }

    /// Lists remote models (read-only; allowed even while another operation is busy).
    pub async fn engine_models(
        &self,
        profile: EngineProfile,
        api_key: Option<String>,
    ) -> Result<Vec<RemoteModel>> {
        let key = self.resolve_engine_key(&profile, api_key)?;
        let use_worker = {
            let st = self.inner.state.read().await;
            st.current_mode == Some(WorkerMode::Api) && st.ready
        };
        if use_worker {
            let resp = {
                let worker = self.inner.worker.lock().await;
                worker
                    .request(
                        WorkerCommand::ApiModels {
                            request_id: None,
                            generation: None,
                            profile: profile.clone(),
                            api_key: Some(key.clone()),
                        },
                        DEFAULT_RPC_TIMEOUT,
                    )
                    .await?
            };
            match resp {
                WorkerEvent::ApiModelsResult { models, .. } => return Ok(models),
                WorkerEvent::Response {
                    ok: false, message, ..
                } => {
                    return Err(CoreError::WorkerRejected(
                        message.unwrap_or_else(|| "Model listing failed".into()),
                    ));
                }
                _ => {
                    return Err(CoreError::WorkerRejected(
                        "Unexpected response to api-models".into(),
                    ));
                }
            }
        }
        Ok(voztra_remote::list_models(&profile, &key).await?)
    }

    /// Runs an explicit connection test against a remote engine profile.
    pub async fn test_engine(
        &self,
        profile: EngineProfile,
        api_key: Option<String>,
    ) -> Result<EngineTest> {
        {
            let st = self.inner.state.read().await;
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
        }
        let key = self.resolve_engine_key(&profile, api_key)?;
        let use_worker = {
            let st = self.inner.state.read().await;
            st.current_mode == Some(WorkerMode::Api) && st.ready
        };
        if use_worker {
            let resp = {
                let worker = self.inner.worker.lock().await;
                worker
                    .request(
                        WorkerCommand::ApiTest {
                            request_id: None,
                            generation: None,
                            profile,
                            api_key: Some(key),
                        },
                        Duration::from_secs(180),
                    )
                    .await?
            };
            match resp {
                WorkerEvent::ApiTestResult { test, .. } => Ok(test),
                WorkerEvent::Response {
                    ok: false, message, ..
                } => Err(CoreError::WorkerRejected(
                    message.unwrap_or_else(|| "API connection test failed".into()),
                )),
                _ => Err(CoreError::WorkerRejected(
                    "Unexpected response to api-test".into(),
                )),
            }
        } else {
            Ok(voztra_remote::test_with_benchmark_wav(&profile, &key).await?)
        }
    }

    fn resolve_engine_key(&self, profile: &EngineProfile, override_key: Option<String>) -> Result<String> {
        if let Some(k) = override_key
            && !k.is_empty()
        {
            return Ok(k);
        }
        if profile.id.is_empty() {
            return Ok(String::new());
        }
        let profiles = self.inner.profiles.lock().expect("profiles poisoned");
        match profiles.credentials(&profile.id) {
            Ok((_, key)) => Ok(key),
            Err(_) => Ok(String::new()),
        }
    }

    // -----------------------------------------------------------------------
    // Confirmations
    // -----------------------------------------------------------------------

    pub async fn request_confirmation(
        &self,
        title: String,
        description: String,
        action: String,
    ) -> Result<bool> {
        let id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.inner
            .state
            .write()
            .await
            .confirmations
            .insert(id.clone(), tx);
        self.broadcast(BackendEvent::Confirmation(ConfirmationRequest {
            id: id.clone(),
            title,
            description,
            action,
        }));
        rx.await.map_err(|_| CoreError::ConfirmationDenied)
    }

    pub async fn answer_confirmation(&self, id: &str, confirmed: bool) -> bool {
        let tx = self.inner.state.write().await.confirmations.remove(id);
        match tx {
            Some(sender) => sender.send(confirmed).is_ok(),
            None => false,
        }
    }

    // -----------------------------------------------------------------------
    // Settings & i18n
    // -----------------------------------------------------------------------

    pub fn get_settings(&self) -> AppSettings {
        self.inner
            .settings
            .lock()
            .expect("settings poisoned")
            .settings()
            .clone()
    }

    pub async fn set_settings(&self, next: AppSettings) -> Result<AppSettings> {
        let locale = next.locale.clone();
        self.inner
            .settings
            .lock()
            .expect("settings poisoned")
            .set(next.clone())?;
        self.inner
            .i18n
            .lock()
            .expect("i18n poisoned")
            .set_locale(&locale);
        self.emit_snapshot().await;
        Ok(next)
    }

    pub async fn update_settings<F>(&self, f: F) -> Result<AppSettings>
    where
        F: FnOnce(&mut AppSettings),
    {
        let updated = self
            .inner
            .settings
            .lock()
            .expect("settings poisoned")
            .update(f)?
            .clone();
        self.inner
            .i18n
            .lock()
            .expect("i18n poisoned")
            .set_locale(&updated.locale);
        self.emit_snapshot().await;
        Ok(updated)
    }

    pub fn load_i18n(&self) -> LocaleLoadReport {
        let mut i18n = self.inner.i18n.lock().expect("i18n poisoned");
        let report = i18n
            .load_dir_report(&self.inner.paths.locales_dir())
            .unwrap_or_default();
        let active_locale = self
            .inner
            .settings
            .lock()
            .expect("settings poisoned")
            .settings()
            .locale
            .clone();
        let _ = i18n.set_locale(&active_locale);
        report
    }

    pub fn i18n_snapshot(&self) -> (String, Vec<LocaleInfo>) {
        let i18n = self.inner.i18n.lock().expect("i18n poisoned");
        (i18n.locale().to_string(), i18n.available_locales())
    }

    // -----------------------------------------------------------------------
    // Native Auto-Updater
    // -----------------------------------------------------------------------

    pub async fn update_state(&self) -> UpdateState {
        self.inner.updater.lock().await.state()
    }

    pub async fn run_update_command(&self, cmd: UpdateCommand) -> Result<UpdateState> {
        let event_tx = self.inner.event_tx.clone();
        let mut updater = self.inner.updater.lock().await;
        let base_state = updater.state();
        let result = updater
            .handle_command(cmd, |pct| {
                let mut st = base_state.clone();
                st.status = voztra_protocol::UpdateStatus::Downloading;
                st.percent = Some(pct);
                let _ = event_tx.send(BackendEvent::Update(st));
            })
            .await;
        let final_state = updater.state();
        self.broadcast(BackendEvent::Update(final_state));
        result
    }

    // -----------------------------------------------------------------------
    // Shutdown
    // -----------------------------------------------------------------------

    pub async fn shutdown(&self) {
        self.inner.shutdown_flag.store(true, Ordering::SeqCst);
        self.abort_microphone().await;
        if let Some(handle) = self.inner.telemetry_task.lock().await.take() {
            handle.abort();
        }
        self.flush_peak_observation(true);
        self.inner.worker.lock().await.shutdown().await;
        if let Some(handle) = self.inner.worker_event_task.lock().await.take() {
            handle.abort();
        }
    }

    // -----------------------------------------------------------------------
    // Background loops
    // -----------------------------------------------------------------------

    fn flush_peak_observation(&self, stop: bool) {
        let obs = {
            let mut peak = self.inner.peak.lock().expect("peak poisoned");
            let date = Utc::now().to_rfc3339();
            if stop {
                peak.stop(date)
            } else {
                peak.take_observation(date)
            }
        };
        if let Some(observation) = obs
            && let Err(err) = self
                .inner
                .observations
                .lock()
                .expect("observations poisoned")
                .record(observation)
        {
            warn!("failed to persist peak memory observation: {err}");
        }
    }

    async fn run_telemetry_loop(&self, interval: Duration) {
        let mut ticker = tokio::time::interval(interval);
        while !self.inner.shutdown_flag.load(Ordering::SeqCst) {
            ticker.tick().await;
            if self.inner.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }
            let worker_pid = self.inner.worker.lock().await.current_pid();
            let metrics = {
                let mut collector = self.inner.telemetry.lock().expect("telemetry poisoned");
                collector.set_core_pid(worker_pid);
                collector.sample()
            };
            let is_whisper_loaded = {
                let st = self.inner.state.read().await;
                st.current_mode == Some(WorkerMode::Whisper)
                    && st.model_state == ModelState::Loaded
            };
            if is_whisper_loaded {
                let tracked_ram = if metrics.core_ram > 0 {
                    metrics.core_ram
                } else {
                    metrics.app_ram
                };
                self.inner
                    .peak
                    .lock()
                    .expect("peak poisoned")
                    .record_sample(tracked_ram);
            }
            self.broadcast(BackendEvent::Metrics(metrics));
        }
    }

    async fn run_worker_event_loop(&self, mut rx: mpsc::UnboundedReceiver<WorkerEventEnvelope>) {
        while let Some(envelope) = rx.recv().await {
            if self.inner.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }
            self.handle_worker_event(envelope).await;
        }
    }

    async fn handle_worker_event(&self, envelope: WorkerEventEnvelope) {
        match envelope.event {
            WorkerEvent::Ready { .. } | WorkerEvent::Response { .. } => {}
            WorkerEvent::ApiModelsResult { .. } | WorkerEvent::ApiTestResult { .. } => {}
            WorkerEvent::Stage {
                job_id, message, ..
            } => {
                self.broadcast(BackendEvent::Stage { job_id, message });
            }
            WorkerEvent::Segment {
                job_id, segment, ..
            } => {
                if let Err(err) = self
                    .inner
                    .history
                    .lock()
                    .expect("history poisoned")
                    .append_segment(&job_id, &segment)
                {
                    warn!(job_id = %job_id, "failed to append segment: {err}");
                }
                self.broadcast(BackendEvent::Segment { job_id, segment });
            }
            WorkerEvent::Progress {
                job_id,
                percent,
                processed,
                duration,
                elapsed,
                speed,
                eta,
                ..
            } => {
                self.broadcast(BackendEvent::Progress {
                    job_id,
                    percent,
                    processed,
                    duration,
                    elapsed,
                    speed,
                    eta,
                });
            }
            WorkerEvent::Download {
                model,
                quantization,
                percent,
                message,
                ..
            } => {
                self.broadcast(BackendEvent::Download {
                    model,
                    quantization,
                    percent,
                    message,
                });
            }
            WorkerEvent::Complete {
                job_id,
                segments,
                usage,
                elapsed,
                duration,
                ..
            } => {
                self.finalize_job_complete(&job_id, segments, usage, elapsed, duration)
                    .await;
            }
            WorkerEvent::Cancelled { job_id, .. } => {
                self.finalize_job_cancelled(&job_id).await;
            }
            WorkerEvent::Error {
                job_id, message, ..
            } => {
                self.handle_worker_error(job_id, message).await;
            }
            WorkerEvent::Metrics { .. } => {}
        }
    }

    async fn finalize_job_complete(
        &self,
        job_id: &str,
        segments: Vec<Segment>,
        usage: Option<ApiUsageRecord>,
        elapsed: Option<f64>,
        duration: Option<f64>,
    ) {
        {
            let mut history = self.inner.history.lock().expect("history poisoned");
            if let Ok(Some(mut job)) = history.get_job(job_id) {
                job.status = JobStatus::Complete;
                job.message = None;
                if !segments.is_empty() {
                    job.segments = segments.clone();
                }
                if usage.is_some() {
                    job.usage = usage.clone();
                }
                let _ = history.upsert_job(&job);
            }
            if let Some(ref rec) = usage {
                let _ = history.record_api_usage(Some(job_id), rec, None);
            }
        }
        self.flush_peak_observation(false);
        {
            let mut st = self.inner.state.write().await;
            if st.active_job_id.as_deref() == Some(job_id) {
                st.active_job_id = None;
            }
            if st.active_mic_job_id.as_deref() == Some(job_id) {
                st.active_mic_job_id = None;
                st.mic_active = false;
            }
        }
        self.inner.job_done_notify.notify_waiters();
        self.broadcast(BackendEvent::JobComplete {
            job_id: job_id.to_string(),
            segments,
            usage,
            elapsed,
            duration,
        });
        self.emit_snapshot().await;
        let _ = self.pump_queue().await;
    }

    async fn finalize_job_cancelled(&self, job_id: &str) {
        {
            let history = self.inner.history.lock().expect("history poisoned");
            let _ = history.set_job_status(job_id, JobStatus::Cancelled, Some("Cancelado"));
        }
        self.flush_peak_observation(false);
        {
            let mut st = self.inner.state.write().await;
            if st.active_job_id.as_deref() == Some(job_id) {
                st.active_job_id = None;
            }
            if st.active_mic_job_id.as_deref() == Some(job_id) {
                st.active_mic_job_id = None;
                st.mic_active = false;
            }
        }
        self.inner.job_done_notify.notify_waiters();
        self.broadcast(BackendEvent::JobCancelled {
            job_id: job_id.to_string(),
        });
        self.emit_snapshot().await;
        let _ = self.pump_queue().await;
    }

    async fn handle_worker_error(&self, job_id: Option<String>, message: String) {
        let is_fatal = job_id.is_none();
        if let Some(ref id) = job_id {
            {
                let history = self.inner.history.lock().expect("history poisoned");
                let _ = history.set_job_status(id, JobStatus::Error, Some(&message));
            }
            self.flush_peak_observation(false);
            let mut st = self.inner.state.write().await;
            if st.active_job_id.as_deref() == Some(id.as_str()) {
                st.active_job_id = None;
            }
            if st.active_mic_job_id.as_deref() == Some(id.as_str()) {
                st.active_mic_job_id = None;
                st.mic_active = false;
            }
            drop(st);
            self.inner.job_done_notify.notify_waiters();
            self.broadcast(BackendEvent::Error {
                job_id,
                message,
            });
            self.emit_snapshot().await;
            let _ = self.pump_queue().await;
            return;
        }

        if is_fatal {
            let (active_id, queued_ids) = {
                let mut st = self.inner.state.write().await;
                let active = st.active_job_id.take();
                let queued: Vec<String> = st.queue.drain(..).collect();
                st.mic_active = false;
                st.active_mic_job_id = None;
                st.ready = false;
                st.loaded = None;
                st.model_state = ModelState::Unloaded;
                st.operation = None;
                st.operation_id = None;
                st.operation_model = None;
                st.error = Some(message.clone());
                (active, queued)
            };
            self.flush_peak_observation(true);
            {
                let history = self.inner.history.lock().expect("history poisoned");
                if let Some(id) = active_id {
                    let _ = history.set_job_status(&id, JobStatus::Interrupted, Some(&message));
                }
                for id in queued_ids {
                    let _ = history.set_job_status(&id, JobStatus::Interrupted, Some(&message));
                }
            }
            self.inner.job_done_notify.notify_waiters();
            self.broadcast(BackendEvent::Error {
                job_id: None,
                message,
            });
            self.emit_snapshot().await;
        }
    }
}

fn resolve_paths(config: &CoreConfig) -> DataPaths {
    match &config.data_dir {
        Some(dir) => DataPaths {
            root: dir.clone(),
            portable: false,
            legacy_root: None,
        },
        None => resolve_data_paths(),
    }
}

fn unwrap_ok_response(event: WorkerEvent, default_msg: &str) -> Result<Value> {
    match event {
        WorkerEvent::Response {
            ok: true, result, ..
        } => Ok(result.unwrap_or(Value::Null)),
        WorkerEvent::Response {
            ok: false, message, ..
        } => Err(CoreError::WorkerRejected(
            message.unwrap_or_else(|| default_msg.to_string()),
        )),
        _ => Err(CoreError::WorkerRejected(default_msg.to_string())),
    }
}
