//! Application coordinator, isolated worker supervision, job queue, and updates.

pub mod error;
pub mod events;
pub mod orchestrator;
pub mod updater;
pub mod worker;

pub use error::{CoreError, Result};
pub use events::{BackendEvent, RenameKind};
pub use orchestrator::{CoreConfig, PeakTracker, VoztraCore};
pub use updater::{
    CURRENT_VERSION, DEFAULT_RELEASES_BASE_URL, NativeUpdater, UpdateAsset, UpdateConfig,
    UpdateManifest, default_platform_manifest, normalize_version, sha256_file_hex, sha256_hex,
};
pub use worker::{
    WORKER_CANCEL_TIMEOUT, WORKER_STARTUP_TIMEOUT, WorkerConfig, WorkerEventEnvelope, WorkerHandle,
    WorkerManager, is_event_current,
};
