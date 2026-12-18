//! Hardware telemetry (CPU, RAM, GPU), non-overlapping usage partitioning,
//! and model hardware/VRAM requirement estimates for Voztra 2.0.

pub mod collector;
pub mod gpu;
pub mod requirements;
pub mod usage;

use thiserror::Error;

pub use collector::{TelemetryCollector, parse_smaps_rollup_uss};
pub use requirements::{
    CpuComparison, CpuReference, MemoryEstimate, MemoryFit, ModelRequirement, REFERENCE_CPUS,
    REFERENCE_DATE, check_vram_fit, compare_cpu, compare_scores, cpu_source, detect_cpu, estimate,
    estimate_quantized_memory, find_reference_cpu, normalize_cpu_name,
};
pub use usage::{UsageSplit, split_usage};

/// Errors surfaced by telemetry operations.
#[derive(Debug, Error)]
pub enum TelemetryError {
    #[error("failed to read system telemetry: {0}")]
    Io(#[from] std::io::Error),
}
