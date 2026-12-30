use std::collections::{HashMap, HashSet};
use std::time::Instant;

use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::enums::device::UsedGpuMemory;
use sysinfo::{CpuRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

use crate::telemetry::{
    GpuMetrics, ProcessRole, TelemetryProvider, TelemetrySnapshot, VramProcess, ZombieTracker,
    is_protected_process, now_unix_ms,
};

pub struct NvmlProvider {
    nvml: Nvml,
    system: System,
    cpu_count: f32,
    last_refresh: Instant,
    zombie_tracker: ZombieTracker,
    #[cfg(windows)]
    nvidia_luids: Vec<(u32, u32)>,
    #[cfg(windows)]
    pdh_reader: Option<crate::win_vram::PdhVramReader>,
}

impl NvmlProvider {
    pub fn new(zombie_min_mib: u64, zombie_ticks: u32) -> Result<Self, String> {
        let nvml = Nvml::init().map_err(|e| format!("NVML init failed: {e}"))?;
        let mut system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing())
                .with_processes(ProcessRefreshKind::everything()),
        )
        .map_err(|e| format!("sysinfo init failed: {e}"))?;
        system.refresh_processes(ProcessesToUpdate::All, true);
        let cpu_count = system.cpus().len().max(1) as f32;
        let last_refresh = Instant::now();

        #[cfg(windows)]
        let nvidia_luids = crate::win_vram::find_nvidia_adapter_luids();
        #[cfg(windows)]
        let pdh_reader = crate::win_vram::PdhVramReader::new().ok();

        Ok(Self {
            nvml,
            system,
            cpu_count,
            last_refresh,
            zombie_tracker: ZombieTracker::new(zombie_min_mib, zombie_ticks),
            #[cfg(windows)]
            nvidia_luids,
            #[cfg(windows)]
            pdh_reader,
        })
    }
}

impl TelemetryProvider for NvmlProvider {
    fn collect(&mut self) -> Result<TelemetrySnapshot, String> {
        let elapsed = self.last_refresh.elapsed();
        if elapsed < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(elapsed));
        }
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        self.last_refresh = Instant::now();

        let driver_version = self
            .nvml
            .sys_driver_version()
            .unwrap_or_else(|_| "unknown".to_string());
        let device_count = self
            .nvml
            .device_count()
            .map_err(|e| format!("NVML device_count failed: {e}"))?;

        let mut gpus = Vec::with_capacity(device_count as usize);
        let mut nvml_pids: HashMap<u32, (u64, bool)> = HashMap::new();

        for idx in 0..device_count {
            let device = self
                .nvml
                .device_by_index(idx)
                .map_err(|e| format!("NVML device_by_index({idx}) failed: {e}"))?;

            let name = device.name().unwrap_or_else(|_| format!("NVIDIA GPU #{idx}"));
            let mem = device
                .memory_info()
                .map_err(|e| format!("NVML memory_info({idx}) failed: {e}"))?;
            let util = device.utilization_rates().ok();
            let temp_c = device.temperature(TemperatureSensor::Gpu).ok();
            let power_mw = device.power_usage().ok();
            let power_limit_mw = device.power_management_limit().ok();
            let sm_clock_mhz = device.clock_info(Clock::Graphics).ok();
            let mem_clock_mhz = device.clock_info(Clock::Memory).ok();
            let fan_pct = device.fan_speed(0).ok();
            let pstate = device.performance_state().ok().map(|p| format!("{p:?}"));

            gpus.push(GpuMetrics {
                index: idx,
                name,
                driver_version: driver_version.clone(),
                vram_total_bytes: mem.total,
                vram_used_bytes: mem.used,
                vram_free_bytes: mem.free,
                temp_c,
                power_mw,
                power_limit_mw,
                gpu_util_pct: util.as_ref().map(|u| u.gpu),
                mem_util_pct: util.as_ref().map(|u| u.memory),
                sm_clock_mhz,
                mem_clock_mhz,
                fan_pct,
                pstate,
            });

            if let Ok(list) = device.running_compute_processes() {
                for p in list {
                    let bytes = match p.used_gpu_memory {
                        UsedGpuMemory::Used(b) => b,
                        UsedGpuMemory::Unavailable => 0,
                    };
                    let entry = nvml_pids.entry(p.pid).or_insert((0, false));
                    entry.0 = entry.0.max(bytes);
                    entry.1 = true;
                }
            }
            if let Ok(list) = device.running_graphics_processes() {
                for p in list {
                    let bytes = match p.used_gpu_memory {
                        UsedGpuMemory::Used(b) => b,
                        UsedGpuMemory::Unavailable => 0,
                    };
                    let entry = nvml_pids.entry(p.pid).or_insert((0, false));
                    entry.0 = entry.0.max(bytes);
                }
            }
        }

        #[cfg(windows)]
        let (pdh_map, source_note) = {
            if self.pdh_reader.is_none() {
                self.pdh_reader = crate::win_vram::PdhVramReader::new().ok();
            }
            match self.pdh_reader.as_mut() {
                Some(reader) => match reader.query(&self.nvidia_luids) {
                    Ok(map) => (
                        map,
                        format!(
                            "NVML + WDDM PDH ({} NVIDIA adapter LUID)",
                            self.nvidia_luids.len()
                        ),
                    ),
                    Err(e) => {
                        self.pdh_reader = None;
                        (HashMap::new(), format!("NVML only (PDH unavailable: {e})"))
                    }
                },
                None => (
                    HashMap::new(),
                    "NVML only (PDH unavailable: init failed)".to_string(),
                ),
            }
        };

        #[cfg(not(windows))]
        let (pdh_map, source_note): (HashMap<u32, (u64, u64)>, String) =
            (HashMap::new(), "NVML".to_string());

        let mut all_pids: HashSet<u32> = HashSet::new();
        all_pids.extend(nvml_pids.keys().copied());
        all_pids.extend(pdh_map.keys().copied());

        let mut processes = Vec::with_capacity(all_pids.len());
        for pid in all_pids {
            let (nvml_bytes, _is_compute) = nvml_pids.get(&pid).copied().unwrap_or((0, false));
            let (pdh_ded, pdh_shared) = pdh_map.get(&pid).copied().unwrap_or((0, 0));
            let dedicated_vram_bytes = pdh_ded.max(nvml_bytes);

            let (name, exe_path, host_ram_bytes, cpu_pct) =
                if let Some(p) = self.system.process(Pid::from_u32(pid)) {
                    let n = p.name().to_string_lossy().into_owned();
                    let path = p
                        .exe()
                        .map(|e| e.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let norm_cpu = (p.cpu_usage() / self.cpu_count).clamp(0.0, 100.0);
                    (n, path, p.memory(), norm_cpu)
                } else {
                    (format!("pid-{pid}"), String::new(), 0, 0.0)
                };

            let role = ProcessRole::classify(&name, &exe_path);
            let is_protected = is_protected_process(pid, &name);

            processes.push(VramProcess {
                pid,
                name,
                exe_path,
                dedicated_vram_bytes,
                shared_vram_bytes: pdh_shared,
                host_ram_bytes,
                cpu_pct,
                role,
                is_protected,
                idle_ticks: 0,
                is_zombie: false,
            });
        }

        processes.sort_by(|a, b| {
            b.dedicated_vram_bytes
                .cmp(&a.dedicated_vram_bytes)
                .then_with(|| b.shared_vram_bytes.cmp(&a.shared_vram_bytes))
                .then_with(|| a.pid.cmp(&b.pid))
        });

        self.zombie_tracker.update(&mut processes);

        Ok(TelemetrySnapshot {
            timestamp_unix_ms: now_unix_ms(),
            gpus,
            processes,
            source_note,
        })
    }
}
