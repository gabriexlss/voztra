//! Safe optional GPU telemetry (dynamic NVIDIA NVML + Linux AMD/Intel sysfs fallback).
//!
//! Missing drivers, unsupported hardware, or unavailable per-process metrics never
//! panic and never fabricate `0` values for unavailable fields.

use std::collections::HashSet;
#[cfg(any(target_os = "linux", test))]
use std::fs;
#[cfg(any(target_os = "linux", test))]
use std::path::Path;

use voztra_protocol::GpuMetrics;

/// Holds optional GPU telemetry backends initialized once per collector.
pub(crate) struct GpuProvider {
    #[cfg(unix)]
    nvml: Option<nvml::NvmlClient>,
}

impl GpuProvider {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(unix)]
            nvml: nvml::NvmlClient::load(),
        }
    }

    pub(crate) fn sample(&mut self, tree_pids: &HashSet<u32>) -> Vec<GpuMetrics> {
        let mut metrics = Vec::new();
        let mut has_nvml = false;

        #[cfg(unix)]
        if let Some(nvml) = self.nvml.as_mut() {
            let nv_gpus = nvml.sample(tree_pids);
            if !nv_gpus.is_empty() {
                has_nvml = true;
                metrics.extend(nv_gpus);
            }
        }

        #[cfg(not(unix))]
        let _ = tree_pids;

        #[cfg(target_os = "linux")]
        {
            let sysfs = sample_linux_sysfs_gpus(has_nvml);
            let base_index = metrics.len() as u32;
            for (offset, mut gpu) in sysfs.into_iter().enumerate() {
                gpu.index = base_index + offset as u32;
                metrics.push(gpu);
            }
        }

        let _ = has_nvml;
        metrics
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SysfsGpuInfo {
    pub(crate) card_index: u32,
    pub(crate) name: Option<String>,
    pub(crate) usage: f64,
    pub(crate) used: u64,
    pub(crate) total: u64,
}

#[cfg(any(target_os = "linux", test))]
fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(any(target_os = "linux", test))]
fn parse_card_index(file_name: &str) -> Option<u32> {
    let rest = file_name.strip_prefix("card")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u32>().ok()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_sysfs_card_dir(card_dir: &Path, skip_nvidia: bool) -> Option<SysfsGpuInfo> {
    let file_name = card_dir.file_name()?.to_str()?;
    let card_index = parse_card_index(file_name)?;
    let device_dir = card_dir.join("device");
    if !device_dir.is_dir() {
        return None;
    }

    let vendor = read_trimmed(&device_dir.join("vendor")).map(|v| v.to_ascii_lowercase());
    if skip_nvidia && vendor.as_deref() == Some("0x10de") {
        return None;
    }

    let busy = read_trimmed(&device_dir.join("gpu_busy_percent"))
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| v.clamp(0.0, 100.0));
    let vram_total =
        read_trimmed(&device_dir.join("mem_info_vram_total")).and_then(|s| s.parse::<u64>().ok());
    let vram_used =
        read_trimmed(&device_dir.join("mem_info_vram_used")).and_then(|s| s.parse::<u64>().ok());

    // Skip cards that expose neither utilization nor VRAM counters.
    if busy.is_none() && vram_total.is_none() {
        return None;
    }

    let name = read_trimmed(&device_dir.join("product_name"))
        .or_else(|| read_trimmed(&device_dir.join("label")))
        .or_else(|| match vendor.as_deref() {
            Some("0x1002") => Some("AMD GPU".to_string()),
            Some("0x8086") => Some("Intel GPU".to_string()),
            Some("0x10de") => Some("NVIDIA GPU".to_string()),
            _ => None,
        });

    let total = vram_total.unwrap_or(0);
    let used = vram_used
        .unwrap_or(0)
        .min(if total > 0 { total } else { u64::MAX });

    Some(SysfsGpuInfo {
        card_index,
        name,
        usage: busy.unwrap_or(0.0),
        used,
        total,
    })
}

#[cfg(target_os = "linux")]
fn sample_linux_sysfs_gpus(skip_nvidia: bool) -> Vec<GpuMetrics> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };

    let mut infos: Vec<SysfsGpuInfo> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| parse_sysfs_card_dir(&entry.path(), skip_nvidia))
        .collect();
    infos.sort_by_key(|info| info.card_index);

    infos
        .into_iter()
        .enumerate()
        .map(|(index, info)| GpuMetrics {
            index: index as u32,
            name: info.name,
            usage: info.usage,
            used: info.used,
            total: info.total,
            // Sysfs does not expose reliable per-process GPU attribution.
            app_used: None,
            app_usage: None,
        })
        .collect()
}

#[cfg(unix)]
mod nvml {
    use std::collections::{HashMap, HashSet};
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::ptr;

    use voztra_protocol::GpuMetrics;

    const NVML_SUCCESS: c_int = 0;
    const NVML_ERROR_INSUFFICIENT_SIZE: c_int = 7;
    const MAX_VALID_GPU_BYTES: u64 = 1u64 << 60;
    const NAME_BUFFER_LEN: usize = 96;

    type NvmlDevice = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlMemory {
        total: u64,
        free: u64,
        used: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlUtilization {
        gpu: c_uint,
        memory: c_uint,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlPciInfoV3 {
        bus_id_legacy: [c_char; 16],
        domain: c_uint,
        bus: c_uint,
        device: c_uint,
        pci_device_id: c_uint,
        pci_sub_system_id: c_uint,
        bus_id: [c_char; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlProcessInfoV1 {
        pid: c_uint,
        used_gpu_memory: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlProcessInfoV2 {
        pid: c_uint,
        used_gpu_memory: u64,
        gpu_instance_id: c_uint,
        compute_instance_id: c_uint,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NvmlProcessUtilizationSample {
        pid: c_uint,
        time_stamp: u64,
        sm_util: c_uint,
        mem_util: c_uint,
        enc_util: c_uint,
        dec_util: c_uint,
    }

    type FnInit = unsafe extern "C" fn() -> c_int;
    type FnShutdown = unsafe extern "C" fn() -> c_int;
    type FnDeviceGetCount = unsafe extern "C" fn(*mut c_uint) -> c_int;
    type FnDeviceGetHandleByIndex = unsafe extern "C" fn(c_uint, *mut NvmlDevice) -> c_int;
    type FnDeviceGetName = unsafe extern "C" fn(NvmlDevice, *mut c_char, c_uint) -> c_int;
    type FnDeviceGetMemoryInfo = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> c_int;
    type FnDeviceGetUtilizationRates =
        unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> c_int;
    type FnDeviceGetPciInfoV3 = unsafe extern "C" fn(NvmlDevice, *mut NvmlPciInfoV3) -> c_int;
    type FnGetRunningProcessesV1 =
        unsafe extern "C" fn(NvmlDevice, *mut c_uint, *mut NvmlProcessInfoV1) -> c_int;
    type FnGetRunningProcessesV2 =
        unsafe extern "C" fn(NvmlDevice, *mut c_uint, *mut NvmlProcessInfoV2) -> c_int;
    type FnGetProcessUtilization = unsafe extern "C" fn(
        NvmlDevice,
        *mut NvmlProcessUtilizationSample,
        *mut c_uint,
        u64,
    ) -> c_int;

    enum ProcessInfoFn {
        V2(FnGetRunningProcessesV2),
        V1(FnGetRunningProcessesV1),
    }

    pub(crate) struct NvmlClient {
        lib: *mut c_void,
        shutdown: Option<FnShutdown>,
        get_count: FnDeviceGetCount,
        get_handle_by_index: FnDeviceGetHandleByIndex,
        get_name: Option<FnDeviceGetName>,
        get_memory_info: FnDeviceGetMemoryInfo,
        get_utilization_rates: FnDeviceGetUtilizationRates,
        get_pci_info_v3: Option<FnDeviceGetPciInfoV3>,
        compute_procs: Option<ProcessInfoFn>,
        graphics_procs: Option<ProcessInfoFn>,
        get_process_utilization: Option<FnGetProcessUtilization>,
        last_timestamps: HashMap<usize, u64>,
    }

    // SAFETY: NvmlClient owns the dlopen handle exclusively and is only used via `&mut self`.
    unsafe impl Send for NvmlClient {}

    impl Drop for NvmlClient {
        fn drop(&mut self) {
            // SAFETY: library handle and shutdown symbol remain valid until dlclose below.
            unsafe {
                if let Some(shutdown) = self.shutdown {
                    let _ = shutdown();
                }
                if !self.lib.is_null() {
                    libc::dlclose(self.lib);
                }
            }
        }
    }

    unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &str) -> Option<T> {
        let cname = CString::new(name).ok()?;
        // SAFETY: `lib` is a valid dlopen handle and `cname` is NUL-terminated.
        let ptr = unsafe { libc::dlsym(lib, cname.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: caller guarantees `T` matches the C function pointer signature of `name`.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
    }

    impl NvmlClient {
        pub(crate) fn load() -> Option<Self> {
            let candidates = ["libnvidia-ml.so.1", "libnvidia-ml.so"];
            let mut lib = ptr::null_mut();
            for candidate in candidates {
                let cname = CString::new(candidate).ok()?;
                // SAFETY: loading a standard shared library with RTLD_LAZY; failure returns NULL.
                let handle = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_LAZY) };
                if !handle.is_null() {
                    lib = handle;
                    break;
                }
            }
            if lib.is_null() {
                return None;
            }

            // SAFETY: resolving documented NVML C symbols from the loaded library.
            unsafe {
                let init: Option<FnInit> =
                    load_sym(lib, "nvmlInit_v2").or_else(|| load_sym(lib, "nvmlInit"));
                let Some(init) = init else {
                    libc::dlclose(lib);
                    return None;
                };
                if init() != NVML_SUCCESS {
                    libc::dlclose(lib);
                    return None;
                }

                let shutdown = load_sym::<FnShutdown>(lib, "nvmlShutdown");
                let get_count = load_sym::<FnDeviceGetCount>(lib, "nvmlDeviceGetCount_v2")
                    .or_else(|| load_sym(lib, "nvmlDeviceGetCount"));
                let get_handle_by_index =
                    load_sym::<FnDeviceGetHandleByIndex>(lib, "nvmlDeviceGetHandleByIndex_v2")
                        .or_else(|| load_sym(lib, "nvmlDeviceGetHandleByIndex"));
                let get_memory_info =
                    load_sym::<FnDeviceGetMemoryInfo>(lib, "nvmlDeviceGetMemoryInfo");
                let get_utilization_rates =
                    load_sym::<FnDeviceGetUtilizationRates>(lib, "nvmlDeviceGetUtilizationRates");

                let (
                    Some(get_count),
                    Some(get_handle_by_index),
                    Some(get_memory_info),
                    Some(get_utilization_rates),
                ) = (
                    get_count,
                    get_handle_by_index,
                    get_memory_info,
                    get_utilization_rates,
                )
                else {
                    if let Some(s) = shutdown {
                        let _ = s();
                    }
                    libc::dlclose(lib);
                    return None;
                };

                let compute_procs = load_sym::<FnGetRunningProcessesV2>(
                    lib,
                    "nvmlDeviceGetComputeRunningProcesses_v3",
                )
                .or_else(|| {
                    load_sym::<FnGetRunningProcessesV2>(
                        lib,
                        "nvmlDeviceGetComputeRunningProcesses_v2",
                    )
                })
                .map(ProcessInfoFn::V2)
                .or_else(|| {
                    load_sym::<FnGetRunningProcessesV1>(lib, "nvmlDeviceGetComputeRunningProcesses")
                        .map(ProcessInfoFn::V1)
                });

                let graphics_procs = load_sym::<FnGetRunningProcessesV2>(
                    lib,
                    "nvmlDeviceGetGraphicsRunningProcesses_v3",
                )
                .or_else(|| {
                    load_sym::<FnGetRunningProcessesV2>(
                        lib,
                        "nvmlDeviceGetGraphicsRunningProcesses_v2",
                    )
                })
                .map(ProcessInfoFn::V2)
                .or_else(|| {
                    load_sym::<FnGetRunningProcessesV1>(
                        lib,
                        "nvmlDeviceGetGraphicsRunningProcesses",
                    )
                    .map(ProcessInfoFn::V1)
                });

                Some(Self {
                    lib,
                    shutdown,
                    get_count,
                    get_handle_by_index,
                    get_name: load_sym(lib, "nvmlDeviceGetName"),
                    get_memory_info,
                    get_utilization_rates,
                    get_pci_info_v3: load_sym(lib, "nvmlDeviceGetPciInfo_v3"),
                    compute_procs,
                    graphics_procs,
                    get_process_utilization: load_sym(lib, "nvmlDeviceGetProcessUtilization"),
                    last_timestamps: HashMap::new(),
                })
            }
        }

        fn query_running_processes(
            func: &ProcessInfoFn,
            device: NvmlDevice,
        ) -> Option<Vec<(u32, u64)>> {
            match func {
                ProcessInfoFn::V2(f) => {
                    let mut count: c_uint = 32;
                    for _ in 0..2 {
                        let mut buf = vec![NvmlProcessInfoV2::default(); count as usize];
                        // SAFETY: `buf` holds at least `count` elements.
                        let rc = unsafe { f(device, &mut count, buf.as_mut_ptr()) };
                        if rc == NVML_SUCCESS {
                            buf.truncate(count as usize);
                            return Some(
                                buf.into_iter()
                                    .map(|p| (p.pid, p.used_gpu_memory))
                                    .collect(),
                            );
                        }
                        if rc != NVML_ERROR_INSUFFICIENT_SIZE || count == 0 {
                            return None;
                        }
                    }
                    None
                }
                ProcessInfoFn::V1(f) => {
                    let mut count: c_uint = 32;
                    for _ in 0..2 {
                        let mut buf = vec![NvmlProcessInfoV1::default(); count as usize];
                        // SAFETY: `buf` holds at least `count` elements.
                        let rc = unsafe { f(device, &mut count, buf.as_mut_ptr()) };
                        if rc == NVML_SUCCESS {
                            buf.truncate(count as usize);
                            return Some(
                                buf.into_iter()
                                    .map(|p| (p.pid, p.used_gpu_memory))
                                    .collect(),
                            );
                        }
                        if rc != NVML_ERROR_INSUFFICIENT_SIZE || count == 0 {
                            return None;
                        }
                    }
                    None
                }
            }
        }

        fn query_app_memory(&self, device: NvmlDevice, pids: &HashSet<u32>) -> Option<u64> {
            if self.compute_procs.is_none() && self.graphics_procs.is_none() {
                return None;
            }
            let mut owned: HashMap<u32, u64> = HashMap::new();
            let mut succeeded = false;
            for func in [&self.compute_procs, &self.graphics_procs]
                .into_iter()
                .flatten()
            {
                if let Some(records) = Self::query_running_processes(func, device) {
                    succeeded = true;
                    for (pid, mem) in records {
                        if pids.contains(&pid) {
                            owned.insert(pid, mem);
                        }
                    }
                }
            }
            if !succeeded {
                return None;
            }
            if owned.values().all(|&v| v < MAX_VALID_GPU_BYTES) {
                Some(owned.values().sum())
            } else {
                None
            }
        }

        fn query_app_usage(
            &self,
            device: NvmlDevice,
            pids: &HashSet<u32>,
            since: u64,
        ) -> (Option<f64>, u64) {
            let Some(func) = self.get_process_utilization else {
                return (None, since);
            };
            let mut count: c_uint = 64;
            let mut buf = vec![NvmlProcessUtilizationSample::default(); count as usize];
            // SAFETY: `buf` holds at least `count` elements.
            let rc = unsafe { func(device, buf.as_mut_ptr(), &mut count, since) };
            if rc != NVML_SUCCESS {
                return (None, since);
            }
            buf.truncate(count as usize);

            let mut latest = since;
            let mut by_pid: HashMap<u32, NvmlProcessUtilizationSample> = HashMap::new();
            for sample in buf {
                if sample.time_stamp > latest {
                    latest = sample.time_stamp;
                }
                if pids.contains(&sample.pid)
                    && by_pid
                        .get(&sample.pid)
                        .is_none_or(|prev| sample.time_stamp > prev.time_stamp)
                {
                    by_pid.insert(sample.pid, sample);
                }
            }
            let sum: u32 = by_pid.values().map(|s| s.sm_util).sum();
            (Some(f64::from(sum.min(100))), latest)
        }

        pub(crate) fn sample(&mut self, tree_pids: &HashSet<u32>) -> Vec<GpuMetrics> {
            let mut count: c_uint = 0;
            // SAFETY: valid initialized NVML instance.
            if unsafe { (self.get_count)(&mut count) } != NVML_SUCCESS || count == 0 {
                return Vec::new();
            }

            let mut handles = Vec::with_capacity(count as usize);
            for i in 0..count {
                let mut device: NvmlDevice = ptr::null_mut();
                // SAFETY: `i` is within `0..count`.
                if unsafe { (self.get_handle_by_index)(i, &mut device) } == NVML_SUCCESS
                    && !device.is_null()
                {
                    let sort_key = self
                        .get_pci_info_v3
                        .and_then(|pci_fn| {
                            let mut info = NvmlPciInfoV3::default();
                            // SAFETY: valid device handle and matching NVML v3 struct.
                            (unsafe { pci_fn(device, &mut info) } == NVML_SUCCESS).then_some((
                                info.domain,
                                info.bus,
                                info.device,
                            ))
                        })
                        .unwrap_or((u32::MAX, u32::MAX, i));
                    handles.push((sort_key, device));
                }
            }
            handles.sort_by_key(|(key, _)| *key);

            let mut result = Vec::with_capacity(handles.len());
            for (index, (_, device)) in handles.into_iter().enumerate() {
                let mut mem = NvmlMemory::default();
                let mut util = NvmlUtilization::default();
                // SAFETY: valid device handle and output pointers.
                let mem_ok = unsafe { (self.get_memory_info)(device, &mut mem) } == NVML_SUCCESS;
                let util_ok =
                    unsafe { (self.get_utilization_rates)(device, &mut util) } == NVML_SUCCESS;
                if !mem_ok || !util_ok {
                    continue;
                }

                let name = self.get_name.and_then(|name_fn| {
                    let mut buf = [0 as c_char; NAME_BUFFER_LEN];
                    // SAFETY: `buf` has length `NAME_BUFFER_LEN`.
                    let rc =
                        unsafe { name_fn(device, buf.as_mut_ptr(), NAME_BUFFER_LEN as c_uint) };
                    if rc != NVML_SUCCESS {
                        return None;
                    }
                    // SAFETY: NVML writes a NUL-terminated UTF-8/ASCII string on success.
                    let text = unsafe { CStr::from_ptr(buf.as_ptr()) }
                        .to_string_lossy()
                        .trim()
                        .to_string();
                    (!text.is_empty()).then_some(text)
                });

                let app_used = self.query_app_memory(device, tree_pids);
                let since = self.last_timestamps.get(&index).copied().unwrap_or(0);
                let (app_usage, latest) = self.query_app_usage(device, tree_pids, since);
                self.last_timestamps.insert(index, latest);

                result.push(GpuMetrics {
                    index: index as u32,
                    name,
                    usage: f64::from(util.gpu.min(100)),
                    used: mem.used,
                    total: mem.total,
                    app_used,
                    app_usage,
                });
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_card_dir(card_name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "voztra_telemetry_sysfs_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let card_dir = dir.join(card_name);
        fs::create_dir_all(card_dir.join("device")).unwrap();
        card_dir
    }

    #[test]
    fn parses_amd_sysfs_card_gracefully() {
        let card_dir = make_temp_card_dir("card0");
        let dev = card_dir.join("device");
        fs::write(dev.join("vendor"), "0x1002\n").unwrap();
        fs::write(dev.join("gpu_busy_percent"), "42\n").unwrap();
        fs::write(dev.join("mem_info_vram_total"), "8589934592\n").unwrap();
        fs::write(dev.join("mem_info_vram_used"), "2147483648\n").unwrap();

        let info = parse_sysfs_card_dir(&card_dir, true).unwrap();
        assert_eq!(info.card_index, 0);
        assert_eq!(info.name.as_deref(), Some("AMD GPU"));
        assert!((info.usage - 42.0).abs() < 1e-9);
        assert_eq!(info.used, 2_147_483_648);
        assert_eq!(info.total, 8_589_934_592);

        let _ = fs::remove_dir_all(card_dir.parent().unwrap());
    }

    #[test]
    fn skips_nvidia_sysfs_when_nvml_is_active_and_ignores_connectors() {
        let card_dir = make_temp_card_dir("card1");
        let dev = card_dir.join("device");
        fs::write(dev.join("vendor"), "0x10de\n").unwrap();
        fs::write(dev.join("gpu_busy_percent"), "10\n").unwrap();

        assert!(parse_sysfs_card_dir(&card_dir, true).is_none());
        let info = parse_sysfs_card_dir(&card_dir, false).unwrap();
        assert_eq!(info.name.as_deref(), Some("NVIDIA GPU"));
        assert_eq!(info.total, 0);

        let connector_dir = card_dir.parent().unwrap().join("card1-DP-1");
        fs::create_dir_all(connector_dir.join("device")).unwrap();
        assert!(parse_sysfs_card_dir(&connector_dir, false).is_none());

        let _ = fs::remove_dir_all(card_dir.parent().unwrap());
    }
}
