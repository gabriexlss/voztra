//! Isolated worker subprocess manager with generation tracking and timeout fallbacks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{debug, info, warn};
use uuid::Uuid;
use voztra_protocol::{WorkerCommand, WorkerEvent, WorkerMode};

use crate::error::{CoreError, Result};

/// Maximum wait for a newly spawned worker process to emit `WorkerEvent::Ready`.
pub const WORKER_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Cooperative cancellation grace window before forced kill & restart.
pub const WORKER_CANCEL_TIMEOUT: Duration = Duration::from_secs(2);

/// Configuration for spawning isolated worker subprocesses.
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub executable: PathBuf,
    pub data_dir: Option<PathBuf>,
    pub startup_timeout: Duration,
    pub cancel_timeout: Duration,
}

impl WorkerConfig {
    pub fn current_exe(data_dir: Option<PathBuf>) -> Result<Self> {
        Ok(Self {
            executable: std::env::current_exe()?,
            data_dir,
            startup_timeout: WORKER_STARTUP_TIMEOUT,
            cancel_timeout: WORKER_CANCEL_TIMEOUT,
        })
    }
}

/// Worker event tagged with the spawning generation that emitted it.
#[derive(Debug, Clone)]
pub struct WorkerEventEnvelope {
    pub generation: u64,
    pub mode: WorkerMode,
    pub event: WorkerEvent,
}

/// Pure helper checking whether an incoming event belongs to `active_generation`.
///
/// Events with an explicit `generation` field must match `active_generation`.
/// Events without one are accepted only if they came from the current reader generation.
pub fn is_event_current(
    active_generation: u64,
    source_generation: u64,
    event_generation: Option<u64>,
) -> bool {
    if source_generation != active_generation {
        return false;
    }
    match event_generation {
        Some(g) => g == active_generation,
        None => true,
    }
}

type RpcWaiter = oneshot::Sender<Result<WorkerEvent>>;

struct SharedWorkerState {
    active_generation: AtomicU64,
    pending: Mutex<HashMap<String, RpcWaiter>>,
    ready_tx: Mutex<Option<(u64, oneshot::Sender<Result<WorkerEvent>>)>>,
}

impl SharedWorkerState {
    fn new() -> Self {
        Self {
            active_generation: AtomicU64::new(0),
            pending: Mutex::new(HashMap::new()),
            ready_tx: Mutex::new(None),
        }
    }

    async fn fail_all_pending(&self, reason: String) {
        let mut pending = self.pending.lock().await;
        for (_, waiter) in pending.drain() {
            let _ = waiter.send(Err(CoreError::WorkerCrashed(reason.clone())));
        }
        let mut ready = self.ready_tx.lock().await;
        if let Some((_, tx)) = ready.take() {
            let _ = tx.send(Err(CoreError::WorkerCrashed(reason)));
        }
    }
}

struct RunningWorker {
    generation: u64,
    mode: WorkerMode,
    pid: Option<u32>,
    child: Child,
    stdin_tx: mpsc::UnboundedSender<String>,
}

/// Supervises a single isolated `--worker whisper` or `--worker api` subprocess.
pub struct WorkerManager {
    config: WorkerConfig,
    event_tx: mpsc::UnboundedSender<WorkerEventEnvelope>,
    shared: Arc<SharedWorkerState>,
    current: Option<RunningWorker>,
}

impl WorkerManager {
    pub fn new(
        config: WorkerConfig,
        event_tx: mpsc::UnboundedSender<WorkerEventEnvelope>,
    ) -> Self {
        Self {
            config,
            event_tx,
            shared: Arc::new(SharedWorkerState::new()),
            current: None,
        }
    }

    pub fn config(&self) -> &WorkerConfig {
        &self.config
    }

    pub fn current_generation(&self) -> u64 {
        self.shared.active_generation.load(Ordering::SeqCst)
    }

    pub fn current_mode(&self) -> Option<WorkerMode> {
        self.current.as_ref().map(|w| w.mode)
    }

    pub fn current_pid(&self) -> Option<u32> {
        self.current.as_ref().and_then(|w| w.pid)
    }

    pub fn is_running(&self) -> bool {
        self.current.is_some()
    }

    /// Kills any running worker, increments `generation`, spawns a new worker in `mode`,
    /// and waits up to `startup_timeout` (default 30s) for `WorkerEvent::Ready`.
    pub async fn spawn(&mut self, mode: WorkerMode) -> Result<WorkerEvent> {
        self.kill().await;

        let generation = self
            .shared
            .active_generation
            .fetch_add(1, Ordering::SeqCst)
            + 1;

        let (ready_tx, ready_rx) = oneshot::channel();
        {
            let mut slot = self.shared.ready_tx.lock().await;
            *slot = Some((generation, ready_tx));
        }

        let mut cmd = Command::new(&self.config.executable);
        cmd.arg("--worker").arg(mode.as_str());
        if let Some(dir) = &self.config.data_dir {
            cmd.arg("--data-dir").arg(dir);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|err| {
            CoreError::WorkerSpawn(format!(
                "failed to spawn {} --worker {}: {err}",
                self.config.executable.display(),
                mode.as_str()
            ))
        })?;

        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CoreError::WorkerSpawn("worker stdin missing".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CoreError::WorkerSpawn("worker stdout missing".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CoreError::WorkerSpawn("worker stderr missing".into()))?;

        // Writer task serializes NDJSON lines to worker stdin.
        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut writer = stdin;
            while let Some(line) = stdin_rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if writer.write_all(b"\n").await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
        });

        // Stderr forwarding task keeps stdout strictly NDJSON.
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    info!(
                        target: "voztra_worker",
                        mode = mode.as_str(),
                        generation,
                        "{line}"
                    );
                }
            }
        });

        // Stdout NDJSON reader task enforces generation staleness filtering and RPC routing.
        let shared = Arc::clone(&self.shared);
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let event: WorkerEvent = match serde_json::from_str(trimmed) {
                    Ok(ev) => ev,
                    Err(err) => {
                        warn!(
                            target: "voztra_worker",
                            mode = mode.as_str(),
                            generation,
                            "ignoring malformed worker NDJSON line: {err}"
                        );
                        continue;
                    }
                };

                let active_gen = shared.active_generation.load(Ordering::SeqCst);
                if !is_event_current(active_gen, generation, event.generation()) {
                    debug!(
                        target: "voztra_worker",
                        source_gen = generation,
                        active_gen,
                        "dropping stale worker event"
                    );
                    continue;
                }

                // Resolve startup readiness waiter.
                if matches!(event, WorkerEvent::Ready { .. }) {
                    let tx = {
                        let mut slot = shared.ready_tx.lock().await;
                        match slot.as_ref() {
                            Some((expected_gen, _)) if *expected_gen == generation => {
                                slot.take().map(|(_, tx)| tx)
                            }
                            _ => None,
                        }
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(Ok(event.clone()));
                    }
                }

                // Resolve request/response RPC waiters.
                if let Some(req_id) = event.request_id()
                    && matches!(
                        event,
                        WorkerEvent::Response { .. }
                            | WorkerEvent::ApiModelsResult { .. }
                            | WorkerEvent::ApiTestResult { .. }
                    )
                {
                    let waiter = shared.pending.lock().await.remove(req_id);
                    if let Some(tx) = waiter {
                        let _ = tx.send(Ok(event.clone()));
                    }
                }

                let _ = event_tx.send(WorkerEventEnvelope {
                    generation,
                    mode,
                    event,
                });
            }

            // EOF reached: if this generation is still active, fail any pending RPCs.
            if shared.active_generation.load(Ordering::SeqCst) == generation {
                shared
                    .fail_all_pending(format!(
                        "worker {} (gen {generation}) exited unexpectedly",
                        mode.as_str()
                    ))
                    .await;
                let _ = event_tx.send(WorkerEventEnvelope {
                    generation,
                    mode,
                    event: WorkerEvent::Error {
                        request_id: None,
                        generation: Some(generation),
                        job_id: None,
                        message: format!("Worker {} encerrou inesperadamente.", mode.as_str()),
                    },
                });
            }
        });

        self.current = Some(RunningWorker {
            generation,
            mode,
            pid,
            child,
            stdin_tx,
        });

        match tokio::time::timeout(self.config.startup_timeout, ready_rx).await {
            Ok(Ok(Ok(ready_event))) => Ok(ready_event),
            Ok(Ok(Err(err))) => {
                self.kill().await;
                Err(err)
            }
            Ok(Err(_)) => {
                self.kill().await;
                Err(CoreError::WorkerCrashed(format!(
                    "worker {} exited before signaling ready",
                    mode.as_str()
                )))
            }
            Err(_) => {
                self.kill().await;
                Err(CoreError::WorkerTimeout(format!(
                    "worker {} did not become ready within {:?}",
                    mode.as_str(),
                    self.config.startup_timeout
                )))
            }
        }
    }

    /// Sends a fire-and-forget command tagged with the active generation.
    pub fn send(&self, mut cmd: WorkerCommand) -> Result<u64> {
        let Some(worker) = &self.current else {
            return Err(CoreError::WorkerCrashed("no active worker process".into()));
        };
        set_command_generation(&mut cmd, worker.generation);
        let json = serde_json::to_string(&cmd)?;
        worker
            .stdin_tx
            .send(json)
            .map_err(|_| CoreError::WorkerCrashed("worker stdin closed".into()))?;
        Ok(worker.generation)
    }

    /// Sends a command and awaits its correlated `Response` / `ApiModelsResult` / `ApiTestResult`.
    pub async fn request(&self, mut cmd: WorkerCommand, timeout: Duration) -> Result<WorkerEvent> {
        let Some(worker) = &self.current else {
            return Err(CoreError::WorkerCrashed("no active worker process".into()));
        };
        let generation = worker.generation;
        let req_id = ensure_request_id(&mut cmd);
        set_command_generation(&mut cmd, generation);

        let (tx, rx) = oneshot::channel();
        self.shared.pending.lock().await.insert(req_id.clone(), tx);

        let json = match serde_json::to_string(&cmd) {
            Ok(j) => j,
            Err(err) => {
                self.shared.pending.lock().await.remove(&req_id);
                return Err(CoreError::Json(err));
            }
        };

        if worker.stdin_tx.send(json).is_err() {
            self.shared.pending.lock().await.remove(&req_id);
            return Err(CoreError::WorkerCrashed("worker stdin closed".into()));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => {
                if self.current_generation() != generation {
                    return Err(CoreError::WorkerStale);
                }
                result
            }
            Ok(Err(_)) => Err(CoreError::WorkerCrashed("RPC waiter dropped".into())),
            Err(_) => {
                self.shared.pending.lock().await.remove(&req_id);
                Err(CoreError::WorkerTimeout(format!(
                    "worker request {req_id} timed out after {timeout:?}"
                )))
            }
        }
    }

    /// Kills the current worker process (if any) and fails all pending RPCs for its generation.
    pub async fn kill(&mut self) {
        if let Some(mut worker) = self.current.take() {
            // Bump generation first so EOF from the killed child is treated as intentional.
            self.shared
                .active_generation
                .fetch_add(1, Ordering::SeqCst);
            let dead_gen = worker.generation;
            let _ = worker.child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), worker.child.wait()).await;
            self.shared
                .fail_all_pending(format!("worker (gen {dead_gen}) shut down"))
                .await;
        }
    }

    /// Forces a clean kill & respawn of the worker in `mode` (guarantees 100% RAM/VRAM release).
    pub async fn kill_and_respawn(&mut self, mode: WorkerMode) -> Result<WorkerEvent> {
        self.kill().await;
        self.spawn(mode).await
    }

    /// Alias for [`Self::kill`] used during orchestrator shutdown.
    pub async fn shutdown(&mut self) {
        self.kill().await;
    }
}

fn ensure_request_id(cmd: &mut WorkerCommand) -> String {
    if let Some(existing) = cmd.request_id() {
        return existing.to_string();
    }
    let id = Uuid::new_v4().to_string();
    match cmd {
        WorkerCommand::Start { request_id, .. }
        | WorkerCommand::Cancel { request_id, .. }
        | WorkerCommand::LiveFrame { request_id, .. }
        | WorkerCommand::LiveEnd { request_id, .. }
        | WorkerCommand::Load { request_id, .. }
        | WorkerCommand::Unload { request_id, .. }
        | WorkerCommand::Catalog { request_id, .. }
        | WorkerCommand::Metadata { request_id, .. }
        | WorkerCommand::Download { request_id, .. }
        | WorkerCommand::Delete { request_id, .. }
        | WorkerCommand::Benchmark { request_id, .. }
        | WorkerCommand::ApiTest { request_id, .. }
        | WorkerCommand::ApiModels { request_id, .. } => {
            *request_id = Some(id.clone());
        }
    }
    id
}

fn set_command_generation(cmd: &mut WorkerCommand, target_gen: u64) {
    match cmd {
        WorkerCommand::Start { generation, .. }
        | WorkerCommand::Cancel { generation, .. }
        | WorkerCommand::LiveFrame { generation, .. }
        | WorkerCommand::LiveEnd { generation, .. }
        | WorkerCommand::Load { generation, .. }
        | WorkerCommand::Unload { generation, .. }
        | WorkerCommand::Catalog { generation, .. }
        | WorkerCommand::Metadata { generation, .. }
        | WorkerCommand::Download { generation, .. }
        | WorkerCommand::Delete { generation, .. }
        | WorkerCommand::Benchmark { generation, .. }
        | WorkerCommand::ApiTest { generation, .. }
        | WorkerCommand::ApiModels { generation, .. } => {
            *generation = Some(target_gen);
        }
    }
}
