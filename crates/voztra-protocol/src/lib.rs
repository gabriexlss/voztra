//! Shared domain types and NDJSON worker protocol for Voztra 2.0.
//!
//! This crate intentionally stays lightweight (only `serde` and `serde_json`)
//! so every workspace crate can depend on it without pulling in UI or inference
//! dependencies.

pub mod engines;
pub mod types;
pub mod updates;
pub mod worker;

pub use engines::{
    ApiProtocol, BASE_PROMPT, EngineProfile, EngineProvider, EngineState, EngineTest,
    InstructionMode, RemoteModel,
};
pub use types::{
    ApiUsageRecord, AudioFile, BenchmarkResult, Device, DeviceKind, ExportFormat, GpuMetrics, Job,
    JobStatus, Metrics, ModelAction, ModelEntry, ModelId, ModelQuantization, ModelState,
    Observation, Options, ParseExportFormatError, PostProcessMode, QuantizationStatus, Segment,
    SegmentTiming, Snapshot, TranscriptionRequest, WordTimestamp,
};
pub use updates::{
    ConfirmationRequest, UpdateCommand, UpdateMode, UpdateState, UpdateStatus, newer_version,
};
pub use worker::{WorkerCommand, WorkerEvent, WorkerMode};
