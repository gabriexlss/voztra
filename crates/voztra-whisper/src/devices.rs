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
        use std::sync::{Mutex, OnceLock};

        static VULKAN_AVAILABLE: OnceLock<bool> = OnceLock::new();
        static VULKAN_ENUM_LOCK: Mutex<()> = Mutex::new(());

        let _guard = VULKAN_ENUM_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let probe_guard = if VULKAN_AVAILABLE.get().is_none() {
            let probe = probe_vulkan_runtime();
            let _ = VULKAN_AVAILABLE.set(probe.is_some());
            probe
        } else {
            None
        };
        let available = VULKAN_AVAILABLE.get().copied().unwrap_or(false);
        if available {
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
        } else {
            tracing::info!("no compatible Vulkan 1.2+ GPU driver detected; using CPU only");
        }
        // Destroy the temporary probe VkInstance only AFTER `ggml-vulkan` has
        // initialized its persistent VkInstance, so the Vulkan loader never
        // dlclose's the ICD while thread-local destructors are registered.
        drop(probe_guard);
    }

    devices
}

/// RAII guard for the temporary Vulkan probe instance.
#[cfg(feature = "vulkan")]
struct VulkanProbeGuard {
    instance: *mut std::ffi::c_void,
    destroy: unsafe extern "system" fn(*mut std::ffi::c_void, *const std::ffi::c_void),
}

#[cfg(feature = "vulkan")]
impl Drop for VulkanProbeGuard {
    fn drop(&mut self) {
        if !self.instance.is_null() {
            // SAFETY: `self.instance` was created by `vkCreateInstance` and destroyed once here.
            unsafe { (self.destroy)(self.instance, std::ptr::null()) };
        }
    }
}

/// Probes the C Vulkan loader safely before invoking `whisper-rs` / `ggml-vulkan`.
///
/// `ggml-vulkan`'s `ggml_vk_instance_init()` uses `vulkan.hpp` without catching
/// `vk::IncompatibleDriverError` / `vk::InitializationFailedError`, which would
/// otherwise call `std::terminate()` across the C FFI boundary on hosts without
/// a Vulkan ICD (such as headless Windows VMs or PCs with basic display drivers).
#[cfg(feature = "vulkan")]
fn probe_vulkan_runtime() -> Option<VulkanProbeGuard> {
    use std::ffi::{c_char, c_void};
    use std::ptr;

    const VK_SUCCESS: i32 = 0;
    const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
    const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
    const VK_API_VERSION_1_2: u32 = (1 << 22) | (2 << 12);

    #[repr(C)]
    struct VkApplicationInfo {
        s_type: u32,
        p_next: *const c_void,
        p_application_name: *const c_char,
        application_version: u32,
        p_engine_name: *const c_char,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    struct VkInstanceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const VkApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const c_char,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const c_char,
    }

    type VkInstance = *mut c_void;

    unsafe extern "system" {
        fn vkEnumerateInstanceVersion(p_api_version: *mut u32) -> i32;
        fn vkCreateInstance(
            p_create_info: *const VkInstanceCreateInfo,
            p_allocator: *const c_void,
            p_instance: *mut VkInstance,
        ) -> i32;
        fn vkEnumeratePhysicalDevices(
            instance: VkInstance,
            p_physical_device_count: *mut u32,
            p_physical_devices: *mut c_void,
        ) -> i32;
        fn vkDestroyInstance(instance: VkInstance, p_allocator: *const c_void);
    }

    let mut api_version: u32 = 0;
    // SAFETY: `api_version` is a valid aligned pointer to `u32`.
    let ver_res = unsafe { vkEnumerateInstanceVersion(&mut api_version) };
    if ver_res != VK_SUCCESS || api_version < VK_API_VERSION_1_2 {
        return None;
    }

    let app_name = c"voztra-probe";
    let app_info = VkApplicationInfo {
        s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
        p_next: ptr::null(),
        p_application_name: app_name.as_ptr(),
        application_version: 1,
        p_engine_name: ptr::null(),
        engine_version: 0,
        api_version,
    };
    let create_info = VkInstanceCreateInfo {
        s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        p_application_info: &app_info,
        enabled_layer_count: 0,
        pp_enabled_layer_names: ptr::null(),
        enabled_extension_count: 0,
        pp_enabled_extension_names: ptr::null(),
    };

    let mut instance: VkInstance = ptr::null_mut();
    // SAFETY: `create_info` and `instance` are valid stack pointers matching Vulkan C ABI.
    let create_res = unsafe { vkCreateInstance(&create_info, ptr::null(), &mut instance) };
    if create_res != VK_SUCCESS || instance.is_null() {
        return None;
    }

    let guard = VulkanProbeGuard {
        instance,
        destroy: vkDestroyInstance,
    };

    let mut device_count: u32 = 0;
    // SAFETY: `instance` is a live VkInstance; passing null buffer queries the device count only.
    let enum_res =
        unsafe { vkEnumeratePhysicalDevices(instance, &mut device_count, ptr::null_mut()) };
    if enum_res == VK_SUCCESS && device_count > 0 {
        Some(guard)
    } else {
        drop(guard);
        None
    }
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
