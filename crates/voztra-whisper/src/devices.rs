//! Compute device discovery for CPU and Vulkan GPU adapters.

use voztra_protocol::{Device, DeviceKind, ModelQuantization};

use crate::error::{Result, WhisperEngineError};

/// Returns the number of logical CPU threads available on this host (always >= 1).
pub fn logical_cpu_count() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
        .max(1)
}

/// Returns the GGML quantization identifiers supported for local Whisper inference.
pub fn supported_compute_types() -> Vec<String> {
    let mut types = Vec::with_capacity(ModelQuantization::ALL.len() + 1);
    types.push("auto".to_string());
    for quant in ModelQuantization::ALL {
        types.push(quant.as_str().to_string());
    }
    types
}

/// Enumerates all usable compute devices (CPU plus Vulkan GPUs when compiled with `vulkan`).
///
/// Always returns at least the `cpu` device and never panics on headless or GPU-less hosts.
pub fn list_devices() -> Vec<Device> {
    let threads = logical_cpu_count();
    let compute_types = supported_compute_types();

    let mut devices = Vec::with_capacity(1);
    devices.push(Device {
        id: "cpu".to_string(),
        name: format!("CPU ({threads} threads)"),
        compute_types: compute_types.clone(),
        kind: DeviceKind::Cpu,
        backend: Some("cpu".to_string()),
        vram_total: None,
        vram_free: None,
    });

    #[cfg(feature = "vulkan")]
    {
        for gpu in whisper_rs::vulkan::list_devices() {
            let name = gpu.name.trim();
            let display_name = if name.is_empty() {
                format!("Vulkan GPU {}", gpu.id)
            } else {
                name.to_string()
            };
            devices.push(Device {
                id: format!("vulkan:{}", gpu.id),
                name: display_name,
                compute_types: compute_types.clone(),
                kind: DeviceKind::Gpu,
                backend: Some("vulkan".to_string()),
                vram_total: (gpu.vram.total > 0).then_some(gpu.vram.total as u64),
                vram_free: (gpu.vram.total > 0).then_some(gpu.vram.free as u64),
            });
        }
    }

    devices
}

/// Parsed compute device selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTarget {
    Cpu,
    Vulkan(i32),
}

impl DeviceTarget {
    /// Parses `"cpu"` or `"vulkan:<index>"` device identifiers.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("cpu") {
            return Ok(Self::Cpu);
        }
        if let Some(rest) = trimmed.strip_prefix("vulkan:") {
            let index: i32 = rest
                .parse()
                .map_err(|_| WhisperEngineError::InvalidDevice(trimmed.to_string()))?;
            if index < 0 {
                return Err(WhisperEngineError::InvalidDevice(trimmed.to_string()));
            }
            return Ok(Self::Vulkan(index));
        }
        Err(WhisperEngineError::InvalidDevice(trimmed.to_string()))
    }

    pub fn use_gpu(self) -> bool {
        matches!(self, Self::Vulkan(_))
    }

    pub fn gpu_index(self) -> i32 {
        match self {
            Self::Cpu => 0,
            Self::Vulkan(idx) => idx,
        }
    }
}
