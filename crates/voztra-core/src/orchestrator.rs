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
    AppSettings, DataPaths, ExportFormat, ExportMetadata, HistorySearchHit, HistoryStore,
    InstanceLock, ObservationStore, ProfileStore, SecretBackend, SettingsStore, ensure_writable,
    export_to_file_with_metadata, resolve_data_paths,
};
use voztra_telemetry::TelemetryCollector;

use crate::error::{CoreError, Result};
use crate::events::{BackendEvent, RenameKind};
use crate::updater::{NativeUpdater, UpdateConfig};
use crate::worker::{
    WORKER_CANCEL_TIMEOUT, WORKER_STARTUP_TIMEOUT, WorkerConfig, WorkerEventEnvelope, WorkerHandle,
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
            || matches!(
                self.model_state,
                ModelState::Loading | ModelState::Unloading
            )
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
    worker_pid: StdMutex<Option<u32>>,
    updater: Mutex<NativeUpdater>,
    update_state_cache: StdMutex<UpdateState>,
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
        update_cfg.automatic = settings.settings().auto_updates;
        if let Some(url) = config.updater_manifest_url.clone() {
            update_cfg.manifest_url = url;
        }
        let updater = NativeUpdater::new(update_cfg)?;
        let initial_update_state = updater.state();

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
                worker_pid: StdMutex::new(None),
                updater: Mutex::new(updater),
                update_state_cache: StdMutex::new(initial_update_state),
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

    fn set_worker_pid(&self, pid: Option<u32>) {
        *self.inner.worker_pid.lock().expect("worker_pid poisoned") = pid;
        self.inner
            .telemetry
            .lock()
            .expect("telemetry poisoned")
            .set_core_pid(pid);
    }

    async fn worker_handle(&self) -> Result<WorkerHandle> {
        let worker = self.inner.worker.lock().await;
        worker
            .handle()
            .ok_or_else(|| CoreError::WorkerCrashed("no active worker process".into()))
    }

    /// Builds a secret-free [`Snapshot`] combining persisted history, profiles, and runtime state.
    ///
    /// Never acquires the `worker` mutex and runs SQLite/store reads on `spawn_blocking`
    /// so UI snapshots stay instant even while slow model RPCs are in flight.
    pub async fn snapshot(&self) -> Snapshot {
        let (
            active_job_id,
            model_state,
            loaded,
            operation,
            operation_id,
            operation_model,
            models,
            cpu_name,
            total_ram,
            ready,
            devices,
            threads,
            error,
        ) = {
            let st = self.inner.state.read().await;
            (
                st.active_job_id.clone(),
                st.model_state,
                st.loaded.clone(),
                st.operation.clone(),
                st.operation_id.clone(),
                st.operation_model.clone(),
                st.models.clone(),
                st.cpu_name.clone(),
                st.total_ram,
                st.ready,
                st.devices.clone(),
                st.threads,
                st.error.clone(),
            )
        };

        let inner = Arc::clone(&self.inner);
        let (stored, observations, engines) = tokio::task::spawn_blocking(move || {
            let stored = inner
                .history
                .lock()
                .expect("history poisoned")
                .load_all()
                .unwrap_or(voztra_storage::StoredHistory {
                    requests: Vec::new(),
                    jobs: Vec::new(),
                });
            let observations = inner
                .observations
                .lock()
                .expect("observations poisoned")
                .observations()
                .to_vec();
            let engines: EngineState = inner.profiles.lock().expect("profiles poisoned").snapshot();
            (stored, observations, engines)
        })
        .await
        .expect("snapshot spawn_blocking task panicked");

        Snapshot {
            engines: Some(engines),
            requests: stored.requests,
            active_job_id,
            model_state,
            loaded,
            operation,
            operation_id,
            operation_model,
            models,
            observations,
            cpu_name,
            total_ram,
            ready,
            devices,
            threads,
            jobs: stored.jobs,
            error,
        }
    }

    pub async fn emit_snapshot(&self) {
        let snap = self.snapshot().await;
        self.broadcast(BackendEvent::Snapshot(snap));
    }

    /// Spawns (or restarts) the isolated worker process in `mode` and applies its `Ready` state.
    pub async fn start_worker(&self, mode: WorkerMode) -> Result<()> {
        let (ready, worker_pid) = {
            let mut worker = self.inner.worker.lock().await;
            let ready = worker.spawn(mode).await?;
            let pid = worker.current_pid();
            (ready, pid)
        };
        self.set_worker_pid(worker_pid);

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
        self.set_worker_pid(None);

        {
            let mut st = self.inner.state.write().await;
            st.reset_worker_state();
            st.error = None;
        }
        self.broadcast(BackendEvent::Notification {
            level: "restarting".into(),
            message: format!("Iniciando motor ({})…", target_mode.as_str()),
        });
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

        let handle = self.worker_handle().await;
        let resp = match handle {
            Ok(h) => {
                h.request(
                    WorkerCommand::Load {
                        request_id: None,
                        generation: None,
                        options: options.clone(),
                    },
                    DEFAULT_LOAD_TIMEOUT,
                )
                .await
            }
            Err(err) => Err(err),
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
            let res = worker.kill_and_respawn(WorkerMode::Whisper).await;
            let pid = worker.current_pid();
            (res, pid)
        };

        match respawn_result {
            (
                Ok(WorkerEvent::Ready {
                    devices,
                    threads,
                    cpu_name,
                    total_ram,
                    models,
                    ..
                }),
                worker_pid,
            ) => {
                self.set_worker_pid(worker_pid);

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
            (Ok(_), _) => {
                self.set_worker_pid(None);
                let mut st = self.inner.state.write().await;
                st.reset_worker_state();
                st.error = Some("Unexpected event after worker respawn".into());
                drop(st);
                self.emit_snapshot().await;
                Err(CoreError::WorkerCrashed("unexpected ready event".into()))
            }
            (Err(err), _) => {
                self.set_worker_pid(None);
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
        let handle = self.worker_handle().await?;
        let resp = handle
            .request(
                WorkerCommand::Catalog {
                    request_id: None,
                    generation: None,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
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
        let handle = self.worker_handle().await?;
        let resp = handle
            .request(
                WorkerCommand::Metadata {
                    request_id: None,
                    generation: None,
                    model,
                    quantization,
                },
                DEFAULT_RPC_TIMEOUT,
            )
            .await?;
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
            st.error = None;
        }
        self.emit_snapshot().await;

        let resp = match self.worker_handle().await {
            Ok(handle) => {
                handle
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
            }
            Err(err) => Err(err),
        };

        let result = resp.and_then(|ev| unwrap_ok_response(ev, "Model download failed"));
        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
            if let Err(ref err) = result {
                st.error = Some(err.to_string());
            }
        }
        self.emit_snapshot().await;
        let val = result?;
        let _ = self.refresh_catalog().await;
        Ok(val)
    }

    pub async fn delete_model(
        &self,
        model: ModelId,
        quantization: Option<ModelQuantization>,
    ) -> Result<Value> {
        {
            let mut st = self.inner.state.write().await;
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
            st.operation = Some("delete".into());
            st.operation_model = Some(model.as_str().to_string());
            st.error = None;
        }
        self.emit_snapshot().await;

        let resp = match self.worker_handle().await {
            Ok(handle) => {
                handle
                    .request(
                        WorkerCommand::Delete {
                            request_id: None,
                            generation: None,
                            model,
                            quantization,
                        },
                        DEFAULT_RPC_TIMEOUT,
                    )
                    .await
            }
            Err(err) => Err(err),
        };

        let result = resp.and_then(|ev| unwrap_ok_response(ev, "Model delete failed"));
        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
            if let Err(ref err) = result {
                st.error = Some(err.to_string());
            }
        }
        self.emit_snapshot().await;
        let val = result?;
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
            st.error = None;
        }
        self.emit_snapshot().await;

        let resp = match self.worker_handle().await {
            Ok(handle) => {
                handle
                    .request(
                        WorkerCommand::Benchmark {
                            request_id: None,
                            generation: None,
                        },
                        DEFAULT_BENCHMARK_TIMEOUT,
                    )
                    .await
            }
            Err(err) => Err(err),
        };

        let parsed = resp
            .and_then(|ev| unwrap_ok_response(ev, "Benchmark failed"))
            .and_then(|val| Ok(serde_json::from_value::<BenchmarkResult>(val)?));

        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
            if let Err(ref err) = parsed {
                st.error = Some(err.to_string());
            }
        }

        let result = match parsed {
            Ok(r) => r,
            Err(err) => {
                self.emit_snapshot().await;
                return Err(err);
            }
        };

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
        let files = tokio::task::spawn_blocking(move || -> Result<Vec<AudioFile>> {
            let mut out = Vec::with_capacity(paths.len());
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
                out.push(AudioFile {
                    id: Uuid::new_v4().to_string(),
                    name,
                    path: path.to_string_lossy().into_owned(),
                });
            }
            Ok(out)
        })
        .await
        .expect("import_paths task panicked")?;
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
                            .set_job_status(&job.id, JobStatus::Error, Some(&err.to_string()));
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

        let send_res = match self.worker_handle().await {
            Ok(handle) => handle.send(cmd),
            Err(err) => Err(err),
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
        let inner = Arc::clone(&self.inner);
        let id = id.to_string();
        let title = title.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut history = inner.history.lock().expect("history poisoned");
            match kind {
                RenameKind::Request => history.rename_request(&id, &title)?,
                RenameKind::Job => history.rename_job(&id, &title)?,
            }
            Ok(())
        })
        .await
        .expect("rename task panicked")?;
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
        let inner = Arc::clone(&self.inner);
        let id = job_id.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            inner
                .history
                .lock()
                .expect("history poisoned")
                .delete_job(&id)?;
            Ok(())
        })
        .await
        .expect("delete_job task panicked")?;
        self.emit_snapshot().await;
        Ok(())
    }

    pub async fn delete_request(&self, request_id: &str) -> Result<()> {
        let inner = Arc::clone(&self.inner);
        let req_id = request_id.to_string();
        let req_jobs = tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
            Ok(inner
                .history
                .lock()
                .expect("history poisoned")
                .get_request(&req_id)?
                .map(|r| r.job_ids)
                .unwrap_or_default())
        })
        .await
        .expect("get_request task panicked")?;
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
        let inner = Arc::clone(&self.inner);
        let req_id = request_id.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            inner
                .history
                .lock()
                .expect("history poisoned")
                .delete_request(&req_id)?;
            Ok(())
        })
        .await
        .expect("delete_request task panicked")?;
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

    /// Searches persisted history using SQLite FTS5 (returning full `Job` rows in rank order).
    /// Blank queries return all jobs ordered by recency.
    pub async fn search_history_jobs(&self, query: &str) -> Result<Vec<Job>> {
        let inner = Arc::clone(&self.inner);
        let query = query.to_string();
        tokio::task::spawn_blocking(move || -> Result<Vec<Job>> {
            let history = inner.history.lock().expect("history poisoned");
            if query.trim().is_empty() {
                return Ok(history.load_all()?.jobs);
            }
            let hits = history.search_history(&query)?;
            let mut jobs = Vec::with_capacity(hits.len());
            for hit in hits {
                if let Some(job) = history.get_job(&hit.job_id)? {
                    jobs.push(job);
                }
            }
            Ok(jobs)
        })
        .await
        .expect("search_history_jobs task panicked")
    }

    /// Fetches a single persisted job by ID via `spawn_blocking`.
    pub async fn get_job(&self, job_id: &str) -> Result<Option<Job>> {
        let inner = Arc::clone(&self.inner);
        let id = job_id.to_string();
        tokio::task::spawn_blocking(move || -> Result<Option<Job>> {
            Ok(inner
                .history
                .lock()
                .expect("history poisoned")
                .get_job(&id)?)
        })
        .await
        .expect("get_job task panicked")
    }

    /// Cancels all queued jobs immediately, sends cooperative `Cancel` to the worker,
    /// and enforces a 2s forced kill & restart fallback if the worker does not stop in time.
    pub async fn cancel(&self) -> Result<()> {
        let (active_job, queued_jobs, mode, active_op, active_op_id) = {
            let mut st = self.inner.state.write().await;
            st.cancelling = true;
            let queued: Vec<String> = st.queue.drain(..).collect();
            (
                st.active_job_id.clone(),
                queued,
                st.current_mode,
                st.operation.clone(),
                st.operation_id.clone(),
            )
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
            if let Ok(handle) = self.worker_handle().await {
                let _ = handle.send(WorkerCommand::Cancel {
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
                self.broadcast(BackendEvent::Notification {
                    level: "restarting".into(),
                    message: "Reiniciando motor após cancelamento…".into(),
                });
                {
                    let history = self.inner.history.lock().expect("history poisoned");
                    let _ =
                        history.set_job_status(&job_id, JobStatus::Cancelled, Some("Cancelado"));
                }
                self.flush_peak_observation(true);
                if let Some(target_mode) = mode {
                    let (respawn_res, new_pid) = {
                        let mut worker = self.inner.worker.lock().await;
                        let res = worker.kill_and_respawn(target_mode).await;
                        let pid = worker.current_pid();
                        (res, pid)
                    };
                    self.set_worker_pid(new_pid);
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
                        self.set_worker_pid(None);
                    }
                }
                self.broadcast(BackendEvent::JobCancelled { job_id });
            }
        } else if matches!(active_op.as_deref(), Some("download") | Some("benchmark"))
            && let Ok(handle) = self.worker_handle().await
        {
            // Cooperatively cancel an active download or benchmark without waiting on RPC locks.
            let _ = handle.send(WorkerCommand::Cancel {
                request_id: active_op_id.clone(),
                generation: None,
                job_id: active_op_id,
            });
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

        let worker_handle = self.worker_handle().await?;
        worker_handle.send(WorkerCommand::Start {
            request_id: None,
            generation: None,
            job_id: job_id.clone(),
            audio_path: None,
            options: Some(options),
            profile,
            api_key,
            microphone: true,
        })?;

        // Forward captured frames (PCM16 LE base64) to the active worker without holding locks.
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
                        if worker_handle
                            .send(WorkerCommand::LiveFrame {
                                request_id: None,
                                generation: None,
                                job_id: forward_job_id.clone(),
                                audio: encoded,
                            })
                            .is_err()
                        {
                            break;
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
        if let Ok(handle) = self.worker_handle().await {
            let _ = handle.send(WorkerCommand::LiveEnd {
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
        let metadata = ExportMetadata::from_job(&job, segments);
        export_to_file_with_metadata(segments, format, Some(&metadata), target_path)?;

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

    /// Async wrapper running transcript export and SQLite update on `spawn_blocking`.
    pub async fn export_job_async(
        &self,
        job_id: &str,
        format: ExportFormat,
        segments_override: Option<Vec<Segment>>,
        target_path: PathBuf,
    ) -> Result<()> {
        let core = self.clone();
        let job_id = job_id.to_string();
        tokio::task::spawn_blocking(move || {
            core.export_job(&job_id, format, segments_override, &target_path)
        })
        .await
        .expect("export_job task panicked")
    }

    // -----------------------------------------------------------------------
    // Engine Profile Operations
    // -----------------------------------------------------------------------

    /// Returns a public copy of an existing engine profile (drafts take precedence).
    pub fn get_engine_profile(&self, id: &str) -> Result<EngineProfile> {
        Ok(self
            .inner
            .profiles
            .lock()
            .expect("profiles poisoned")
            .get(id)?)
    }

    /// Saves a remote profile with explicit `remember` semantics.
    pub async fn save_engine(
        &self,
        profile: EngineProfile,
        api_key: Option<&str>,
        remember: bool,
    ) -> Result<EngineProfile> {
        self.save_engine_preserving(profile, api_key, Some(remember))
            .await
    }

    /// Saves a remote profile while preserving any stored OS keyring secret when
    /// `api_key` is `None` and `remember` is `None` (or `Some(true)`).
    pub async fn save_engine_preserving(
        &self,
        profile: EngineProfile,
        api_key: Option<&str>,
        remember: Option<bool>,
    ) -> Result<EngineProfile> {
        let effective_remember = match remember {
            Some(flag) => flag,
            None => {
                if api_key.is_none() && !profile.id.is_empty() {
                    profile_has_stored_key_on_disk(&self.inner.paths.engines_file(), &profile.id)
                } else {
                    false
                }
            }
        };
        let inner = Arc::clone(&self.inner);
        let key_owned = api_key.map(ToOwned::to_owned);
        let saved = tokio::task::spawn_blocking(move || -> Result<EngineProfile> {
            Ok(inner.profiles.lock().expect("profiles poisoned").save(
                profile,
                key_owned.as_deref(),
                effective_remember,
                false,
            )?)
        })
        .await
        .expect("save_engine task panicked")?;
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
            let handle = self.worker_handle().await?;
            let resp = handle
                .request(
                    WorkerCommand::ApiModels {
                        request_id: None,
                        generation: None,
                        profile: profile.clone(),
                        api_key: Some(key.clone()),
                    },
                    DEFAULT_RPC_TIMEOUT,
                )
                .await?;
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
        let use_worker = {
            let mut st = self.inner.state.write().await;
            if st.is_busy() {
                return Err(CoreError::Busy("Another operation is in progress".into()));
            }
            st.operation = Some("test".into());
            st.operation_model = Some(profile.model.clone());
            st.error = None;
            st.current_mode == Some(WorkerMode::Api) && st.ready
        };
        self.emit_snapshot().await;

        let key = match self.resolve_engine_key(&profile, api_key) {
            Ok(k) => k,
            Err(err) => {
                let mut st = self.inner.state.write().await;
                st.operation = None;
                st.operation_model = None;
                st.error = Some(err.to_string());
                drop(st);
                self.emit_snapshot().await;
                return Err(err);
            }
        };

        let result = if use_worker {
            match self.worker_handle().await {
                Ok(handle) => {
                    match handle
                        .request(
                            WorkerCommand::ApiTest {
                                request_id: None,
                                generation: None,
                                profile,
                                api_key: Some(key),
                            },
                            Duration::from_secs(180),
                        )
                        .await
                    {
                        Ok(WorkerEvent::ApiTestResult { test, .. }) => Ok(test),
                        Ok(WorkerEvent::Response {
                            ok: false, message, ..
                        }) => Err(CoreError::WorkerRejected(
                            message.unwrap_or_else(|| "API connection test failed".into()),
                        )),
                        Ok(_) => Err(CoreError::WorkerRejected(
                            "Unexpected response to api-test".into(),
                        )),
                        Err(err) => Err(err),
                    }
                }
                Err(err) => Err(err),
            }
        } else {
            Ok(voztra_remote::test_with_benchmark_wav(&profile, &key).await?)
        };

        {
            let mut st = self.inner.state.write().await;
            st.operation = None;
            st.operation_id = None;
            st.operation_model = None;
            if let Err(ref err) = result {
                st.error = Some(err.to_string());
            }
        }
        self.emit_snapshot().await;
        result
    }

    fn resolve_engine_key(
        &self,
        profile: &EngineProfile,
        override_key: Option<String>,
    ) -> Result<String> {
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

    /// Returns `(active_locale, available_locales, merged_strings, locales_dir)`.
    ///
    /// Merges fallback catalogs (`pt-BR -> en-US -> active`) so partial community
    /// JSON locale files still render every UI string without blank labels.
    pub fn i18n_payload_data(&self) -> (String, Vec<LocaleInfo>, HashMap<String, String>, PathBuf) {
        let locales_dir = self.inner.paths.locales_dir();
        let mut i18n = self.inner.i18n.lock().expect("i18n poisoned");
        let _ = i18n.load_dir_report(&locales_dir);
        let active = i18n.locale().to_string();
        let locales = i18n.available_locales();
        let mut strings = HashMap::new();
        for code in [
            voztra_i18n::DEFAULT_LOCALE,
            voztra_i18n::FALLBACK_LOCALE,
            active.as_str(),
        ] {
            if let Some(catalog) = i18n.catalog(code) {
                for (k, v) in &catalog.strings {
                    strings.insert(k.clone(), v.clone());
                }
            }
        }
        (active, locales, strings, locales_dir)
    }

    /// Switches the active locale, persists it to `settings.json`, and returns the updated payload data.
    pub async fn set_locale(
        &self,
        code: &str,
    ) -> Result<(String, Vec<LocaleInfo>, HashMap<String, String>, PathBuf)> {
        let locales_dir = self.inner.paths.locales_dir();
        let ok = {
            let mut i18n = self.inner.i18n.lock().expect("i18n poisoned");
            let _ = i18n.load_dir_report(&locales_dir);
            i18n.set_locale(code)
        };
        if !ok {
            return Err(CoreError::NotFound(format!("Locale '{code}'")));
        }
        let code_owned = code.to_string();
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || -> Result<()> {
            inner
                .settings
                .lock()
                .expect("settings poisoned")
                .update(|s| {
                    s.locale = code_owned;
                })?;
            Ok(())
        })
        .await
        .expect("set_locale settings task panicked")?;
        Ok(self.i18n_payload_data())
    }

    /// Updates optional `theme` and/or `locale` settings atomically.
    pub async fn update_settings_fields(
        &self,
        theme: Option<String>,
        locale: Option<String>,
    ) -> Result<AppSettings> {
        let parsed_theme = match theme.as_deref() {
            None => None,
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "system" => Some(voztra_storage::ThemePreference::System),
                "light" => Some(voztra_storage::ThemePreference::Light),
                "dark" => Some(voztra_storage::ThemePreference::Dark),
                other => {
                    return Err(CoreError::Validation(format!(
                        "Invalid theme preference '{other}' (expected system, light, or dark)"
                    )));
                }
            },
        };
        if let Some(ref code) = locale {
            let locales_dir = self.inner.paths.locales_dir();
            let mut i18n = self.inner.i18n.lock().expect("i18n poisoned");
            let _ = i18n.load_dir_report(&locales_dir);
            if !i18n.set_locale(code) {
                return Err(CoreError::NotFound(format!("Locale '{code}'")));
            }
        }
        let inner = Arc::clone(&self.inner);
        let updated = tokio::task::spawn_blocking(move || -> Result<AppSettings> {
            let next = inner
                .settings
                .lock()
                .expect("settings poisoned")
                .update(|s| {
                    if let Some(t) = parsed_theme {
                        s.theme = t;
                    }
                    if let Some(l) = locale {
                        s.locale = l;
                    }
                })?
                .clone();
            Ok(next)
        })
        .await
        .expect("update_settings_fields task panicked")?;
        self.emit_snapshot().await;
        Ok(updated)
    }

    // -----------------------------------------------------------------------
    // Native Auto-Updater
    // -----------------------------------------------------------------------

    /// Returns the cached [`UpdateState`] immediately without waiting on in-flight downloads.
    pub async fn update_state(&self) -> UpdateState {
        self.inner
            .update_state_cache
            .lock()
            .expect("update_state_cache poisoned")
            .clone()
    }

    pub async fn run_update_command(&self, cmd: UpdateCommand) -> Result<UpdateState> {
        let event_tx = self.inner.event_tx.clone();
        let inner = Arc::clone(&self.inner);
        let mut updater = self.inner.updater.lock().await;
        let base_state = updater.state();
        let result = updater
            .handle_command(cmd, |pct| {
                let mut st = base_state.clone();
                st.status = voztra_protocol::UpdateStatus::Downloading;
                st.percent = Some(pct);
                *inner
                    .update_state_cache
                    .lock()
                    .expect("update_state_cache poisoned") = st.clone();
                let _ = event_tx.send(BackendEvent::Update(st));
            })
            .await;
        let final_state = updater.state();
        *self
            .inner
            .update_state_cache
            .lock()
            .expect("update_state_cache poisoned") = final_state.clone();
        self.broadcast(BackendEvent::Update(final_state));
        result
    }

    /// Updates and persists the automatic update preference.
    pub async fn set_automatic_updates(&self, automatic: bool) -> Result<UpdateState> {
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || -> Result<()> {
            inner
                .settings
                .lock()
                .expect("settings poisoned")
                .update(|s| {
                    s.auto_updates = automatic;
                })?;
            Ok(())
        })
        .await
        .expect("set_automatic_updates task panicked")?;
        let state = {
            let mut updater = self.inner.updater.lock().await;
            updater.set_automatic(automatic)
        };
        *self
            .inner
            .update_state_cache
            .lock()
            .expect("update_state_cache poisoned") = state.clone();
        self.broadcast(BackendEvent::Update(state.clone()));
        Ok(state)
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
        self.set_worker_pid(None);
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
            let worker_pid = *self.inner.worker_pid.lock().expect("worker_pid poisoned");
            let metrics = {
                let mut collector = self.inner.telemetry.lock().expect("telemetry poisoned");
                collector.set_core_pid(worker_pid);
                collector.sample()
            };
            let is_whisper_loaded = {
                let st = self.inner.state.read().await;
                st.current_mode == Some(WorkerMode::Whisper) && st.model_state == ModelState::Loaded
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
            WorkerEvent::Metrics {
                cpu,
                app_cpu,
                ram,
                total_ram,
                app_ram,
                core_ram,
                gpus,
                ..
            } => {
                self.broadcast(BackendEvent::Metrics(voztra_protocol::Metrics {
                    cpu,
                    app_cpu,
                    ram,
                    total_ram,
                    app_ram,
                    core_ram,
                    memory_kind: "worker".into(),
                    gpus,
                }));
            }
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
            self.broadcast(BackendEvent::Error { job_id, message });
            self.emit_snapshot().await;
            let _ = self.pump_queue().await;
            return;
        }

        if is_fatal {
            self.set_worker_pid(None);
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

fn profile_has_stored_key_on_disk(path: &Path, profile_id: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    value
        .get("records")
        .and_then(Value::as_array)
        .is_some_and(|records| {
            records.iter().any(|rec| {
                rec.get("profile")
                    .and_then(|p| p.get("id"))
                    .and_then(Value::as_str)
                    == Some(profile_id)
                    && rec
                        .get("hasStoredKey")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
        })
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
