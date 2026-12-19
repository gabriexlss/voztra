//! System and Voztra process-tree CPU, RAM, and GPU telemetry collector.

use std::collections::{HashMap, HashSet, VecDeque};

use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind,
    System,
};
use voztra_protocol::Metrics;

use crate::gpu::GpuProvider;

const UNKNOWN_CPU_NAME: &str = "Processador não identificado";

/// Parses `Private_Clean + Private_Dirty` (in KiB) from Linux `/proc/<pid>/smaps_rollup`
/// and converts the sum to bytes (USS).
pub fn parse_smaps_rollup_uss(content: &str) -> Option<u64> {
    let mut private_clean_kib: Option<u64> = None;
    let mut private_dirty_kib: Option<u64> = None;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Private_Clean:") {
            private_clean_kib = parse_kib_field(rest);
        } else if let Some(rest) = line.strip_prefix("Private_Dirty:") {
            private_dirty_kib = parse_kib_field(rest);
        }
    }

    match (private_clean_kib, private_dirty_kib) {
        (Some(clean), Some(dirty)) => clean.checked_add(dirty)?.checked_mul(1024),
        (Some(clean), None) => clean.checked_mul(1024),
        (None, Some(dirty)) => dirty.checked_mul(1024),
        (None, None) => None,
    }
}

fn parse_kib_field(rest: &str) -> Option<u64> {
    rest.split_whitespace().next()?.parse::<u64>().ok()
}

#[cfg(target_os = "linux")]
fn read_process_uss(pid: u32) -> Option<u64> {
    let content = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    parse_smaps_rollup_uss(&content)
}

#[cfg(not(target_os = "linux"))]
fn read_process_uss(_pid: u32) -> Option<u64> {
    None
}

#[cfg(target_os = "linux")]
fn read_linux_cpu_model_name() -> Option<String> {
    let content = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("model name")
            && let Some((_, value)) = rest.split_once(':')
        {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[inline]
fn sanitize_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Samples host CPU/RAM/GPU metrics and aggregates the Voztra process tree.
pub struct TelemetryCollector {
    system: System,
    root_pid: u32,
    core_pid: Option<u32>,
    extra_pids: HashSet<u32>,
    gpu_provider: GpuProvider,
}

impl Default for TelemetryCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryCollector {
    /// Creates a collector rooted at the current process PID.
    pub fn new() -> Self {
        Self::for_root_pid(std::process::id())
    }

    /// Creates a collector rooted at `root_pid`, aggregating all descendant worker processes.
    pub fn for_root_pid(root_pid: u32) -> Self {
        let refresh = RefreshKind::new()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything())
            .with_processes(ProcessRefreshKind::new().with_cpu().with_memory());
        let system = System::new_with_specifics(refresh);
        Self {
            system,
            root_pid,
            core_pid: None,
            extra_pids: HashSet::new(),
            gpu_provider: GpuProvider::new(),
        }
    }

    /// Sets the dedicated worker PID whose memory is reported as `core_ram`.
    pub fn set_core_pid(&mut self, pid: Option<u32>) {
        self.core_pid = pid;
    }

    /// Explicitly includes an additional worker PID in the aggregated Voztra process tree.
    pub fn register_worker_pid(&mut self, pid: u32) {
        self.extra_pids.insert(pid);
    }

    /// Removes a previously registered worker PID from the explicit tracking set.
    pub fn unregister_worker_pid(&mut self, pid: u32) {
        self.extra_pids.remove(&pid);
    }

    /// Returns the detected CPU brand string.
    pub fn cpu_name(&self) -> String {
        if let Some(brand) = self
            .system
            .cpus()
            .first()
            .map(|c| c.brand().trim())
            .filter(|s| !s.is_empty())
        {
            return brand.to_string();
        }
        #[cfg(target_os = "linux")]
        if let Some(name) = read_linux_cpu_model_name() {
            return name;
        }
        UNKNOWN_CPU_NAME.to_string()
    }

    /// Returns the number of logical CPU cores (always at least `1`).
    pub fn logical_cores(&self) -> usize {
        self.system.cpus().len().max(1)
    }

    /// Returns total physical RAM in bytes from the most recent refresh.
    pub fn total_ram(&self) -> u64 {
        self.system.total_memory()
    }

    /// Collects a full system + Voztra process-tree telemetry snapshot.
    pub fn sample(&mut self) -> Metrics {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            ProcessRefreshKind::new().with_cpu().with_memory(),
        );

        let tree_pids = self.collect_process_tree();
        let cores = self.logical_cores() as f64;

        let mut app_cpu_raw = 0.0;
        let mut app_ram: u64 = 0;
        let mut used_fallback_rss = false;

        for &pid in &tree_pids {
            let sys_pid = Pid::from_u32(pid);
            let Some(proc_info) = self.system.process(sys_pid) else {
                continue;
            };
            let proc_cpu = f64::from(proc_info.cpu_usage());
            if proc_cpu.is_finite() {
                app_cpu_raw += proc_cpu / cores;
            }
            if let Some(uss) = read_process_uss(pid) {
                app_ram = app_ram.saturating_add(uss);
            } else {
                used_fallback_rss = true;
                app_ram = app_ram.saturating_add(proc_info.memory());
            }
        }

        let memory_kind = if used_fallback_rss || tree_pids.is_empty() {
            "rss"
        } else {
            "uss"
        };

        let core_target = self.core_pid.unwrap_or(self.root_pid);
        let core_ram = self.sample_single_process_ram(core_target);

        let gpus = self.gpu_provider.sample(&tree_pids);

        Metrics {
            cpu: sanitize_percent(f64::from(self.system.global_cpu_usage())),
            app_cpu: sanitize_percent(app_cpu_raw),
            ram: self.system.used_memory(),
            total_ram: self.system.total_memory(),
            app_ram,
            core_ram,
            memory_kind: memory_kind.to_string(),
            gpus,
        }
    }

    fn collect_process_tree(&self) -> HashSet<u32> {
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for (pid, proc_info) in self.system.processes() {
            if let Some(parent) = proc_info.parent() {
                children
                    .entry(parent.as_u32())
                    .or_default()
                    .push(pid.as_u32());
            }
        }

        let mut tree = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(self.root_pid);
        for &extra in &self.extra_pids {
            queue.push_back(extra);
        }

        while let Some(pid) = queue.pop_front() {
            if !tree.insert(pid) {
                continue;
            }
            if let Some(direct_children) = children.get(&pid) {
                for &child in direct_children {
                    if !tree.contains(&child) {
                        queue.push_back(child);
                    }
                }
            }
        }
        tree
    }

    fn sample_single_process_ram(&self, pid: u32) -> u64 {
        if let Some(uss) = read_process_uss(pid) {
            return uss;
        }
        self.system
            .process(Pid::from_u32(pid))
            .map_or(0, |p| p.memory())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_smaps_rollup_uss_bytes() {
        let sample = "\
55e4c2a00000-7ffdc1234000 ---p 00000000 00:00 0 [rollup]
Rss:               12344 kB
Pss:                9000 kB
Shared_Clean:       3000 kB
Shared_Dirty:        100 kB
Private_Clean:      4200 kB
Private_Dirty:      1024 kB
Referenced:        10000 kB
";
        assert_eq!(parse_smaps_rollup_uss(sample), Some((4200 + 1024) * 1024));
        assert_eq!(parse_smaps_rollup_uss("Rss: 500 kB\n"), None);
    }

    #[test]
    fn live_sample_reports_valid_host_and_process_metrics() {
        let mut collector = TelemetryCollector::new();
        let metrics = collector.sample();

        assert!(metrics.total_ram > 0, "expected positive total_ram");
        assert!(metrics.ram <= metrics.total_ram);
        assert!(metrics.app_ram > 0, "expected positive app_ram");
        assert!(metrics.core_ram > 0, "expected positive core_ram");
        assert!(metrics.cpu.is_finite() && (0.0..=100.0).contains(&metrics.cpu));
        assert!(metrics.app_cpu.is_finite() && (0.0..=100.0).contains(&metrics.app_cpu));
        assert!(
            metrics.memory_kind == "uss" || metrics.memory_kind == "rss",
            "unexpected memory_kind: {}",
            metrics.memory_kind
        );
        assert!(collector.logical_cores() >= 1);
        assert!(!collector.cpu_name().is_empty());

        for gpu in &metrics.gpus {
            assert!(gpu.usage.is_finite() && (0.0..=100.0).contains(&gpu.usage));
            if let Some(app_usage) = gpu.app_usage {
                assert!(app_usage.is_finite() && (0.0..=100.0).contains(&app_usage));
            }
        }
    }
}
