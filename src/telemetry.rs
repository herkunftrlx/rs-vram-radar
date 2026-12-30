use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessRole {
    LlmMl,
    Desktop,
    Browser,
    App,
}

impl ProcessRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LlmMl => "LLM/ML",
            Self::Desktop => "Desktop",
            Self::Browser => "Browser",
            Self::App => "App",
        }
    }

    pub fn classify(name: &str, exe_path: &str) -> Self {
        let lower_name = name.to_ascii_lowercase();
        let lower_path = exe_path.to_ascii_lowercase();

        const LLM_KEYWORDS: &[&str] = &[
            "ollama",
            "llama",
            "lm studio",
            "lmstudio",
            "vllm",
            "kobold",
            "text-generation",
            "tgi",
            "whisper",
            "comfyui",
            "stable-diffusion",
            "exllama",
            "tabbyapi",
            "tensorrt",
            "triton",
            "pytorch",
        ];
        if LLM_KEYWORDS
            .iter()
            .any(|k| lower_name.contains(k) || lower_path.contains(k))
            || matches!(
                lower_name.as_str(),
                "python.exe" | "python3.exe" | "pythonw.exe" | "python" | "python3"
            )
        {
            return Self::LlmMl;
        }

        const DESKTOP_NAMES: &[&str] = &[
            "dwm.exe",
            "explorer.exe",
            "shellhost.exe",
            "shellexperiencehost.exe",
            "startmenuexperiencehost.exe",
            "searchhost.exe",
            "lockapp.exe",
            "textinputhost.exe",
            "csrss.exe",
            "winlogon.exe",
            "taskmgr.exe",
            "nvidia overlay.exe",
            "nvdisplay.container.exe",
            "system",
            "registry",
            "smss.exe",
            "wininit.exe",
            "lsass.exe",
            "services.exe",
        ];
        if DESKTOP_NAMES.contains(&lower_name.as_str()) {
            return Self::Desktop;
        }

        const BROWSER_NAMES: &[&str] = &[
            "brave.exe",
            "chrome.exe",
            "msedge.exe",
            "firefox.exe",
            "opera.exe",
            "vivaldi.exe",
            "zen.exe",
            "arc.exe",
        ];
        if BROWSER_NAMES.contains(&lower_name.as_str()) {
            return Self::Browser;
        }

        Self::App
    }
}

pub fn is_protected_process(pid: u32, name: &str) -> bool {
    if pid <= 4 {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "dwm.exe"
            | "csrss.exe"
            | "winlogon.exe"
            | "lsass.exe"
            | "services.exe"
            | "explorer.exe"
            | "shellhost.exe"
            | "smss.exe"
            | "wininit.exe"
            | "system"
    )
}

#[derive(Debug, Clone)]
pub struct GpuMetrics {
    pub index: u32,
    pub name: String,
    pub driver_version: String,
    pub vram_total_bytes: u64,
    pub vram_used_bytes: u64,
    pub vram_free_bytes: u64,
    pub temp_c: Option<u32>,
    pub power_mw: Option<u32>,
    pub power_limit_mw: Option<u32>,
    pub gpu_util_pct: Option<u32>,
    pub mem_util_pct: Option<u32>,
    pub sm_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub fan_pct: Option<u32>,
    pub pstate: Option<String>,
}

impl GpuMetrics {
    pub fn vram_used_pct(&self) -> f64 {
        if self.vram_total_bytes == 0 {
            0.0
        } else {
            (self.vram_used_bytes as f64 / self.vram_total_bytes as f64) * 100.0
        }
    }

    pub fn vram_total_mib(&self) -> u64 {
        self.vram_total_bytes / MIB
    }

    pub fn vram_used_mib(&self) -> u64 {
        self.vram_used_bytes / MIB
    }

    pub fn vram_free_mib(&self) -> u64 {
        self.vram_free_bytes / MIB
    }

    pub fn power_watts(&self) -> Option<f64> {
        self.power_mw.map(|mw| mw as f64 / 1000.0)
    }

    pub fn power_limit_watts(&self) -> Option<f64> {
        self.power_limit_mw.map(|mw| mw as f64 / 1000.0)
    }
}

#[derive(Debug, Clone)]
pub struct VramProcess {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
    pub dedicated_vram_bytes: u64,
    pub shared_vram_bytes: u64,
    pub host_ram_bytes: u64,
    pub cpu_pct: f32,
    pub role: ProcessRole,
    pub is_protected: bool,
    pub idle_ticks: u32,
    pub is_zombie: bool,
}

impl VramProcess {
    pub fn dedicated_mib(&self) -> f64 {
        self.dedicated_vram_bytes as f64 / MIB as f64
    }

    pub fn shared_mib(&self) -> f64 {
        self.shared_vram_bytes as f64 / MIB as f64
    }

    pub fn host_ram_mib(&self) -> f64 {
        self.host_ram_bytes as f64 / MIB as f64
    }
}

#[derive(Debug, Clone)]
pub struct TelemetrySnapshot {
    pub timestamp_unix_ms: u64,
    pub gpus: Vec<GpuMetrics>,
    pub processes: Vec<VramProcess>,
    pub source_note: String,
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn format_mib(bytes: u64) -> String {
    let mib = bytes as f64 / MIB as f64;
    if mib >= 100.0 {
        format!("{mib:.0} MiB")
    } else if mib >= 10.0 {
        format!("{mib:.1} MiB")
    } else {
        format!("{mib:.2} MiB")
    }
}

#[derive(Debug, Clone)]
pub struct ZombieTracker {
    idle_counts: HashMap<u32, u32>,
    min_vram_bytes: u64,
    cpu_idle_threshold: f32,
    trigger_ticks: u32,
}

impl ZombieTracker {
    pub fn new(min_vram_mib: u64, trigger_ticks: u32) -> Self {
        Self {
            idle_counts: HashMap::new(),
            min_vram_bytes: min_vram_mib.saturating_mul(MIB),
            cpu_idle_threshold: 0.5,
            trigger_ticks: trigger_ticks.max(1),
        }
    }

    pub fn update(&mut self, processes: &mut [VramProcess]) {
        let mut live_pids = HashSet::with_capacity(processes.len());
        for proc in processes.iter_mut() {
            live_pids.insert(proc.pid);
            let eligible = !proc.is_protected
                && proc.dedicated_vram_bytes >= self.min_vram_bytes
                && proc.cpu_pct < self.cpu_idle_threshold;
            let count = if eligible {
                let entry = self.idle_counts.entry(proc.pid).or_insert(0);
                *entry = entry.saturating_add(1);
                *entry
            } else {
                self.idle_counts.remove(&proc.pid);
                0
            };
            proc.idle_ticks = count;
            proc.is_zombie = count >= self.trigger_ticks;
        }
        self.idle_counts.retain(|pid, _| live_pids.contains(pid));
    }
}

pub trait TelemetryProvider {
    fn collect(&mut self) -> Result<TelemetrySnapshot, String>;
    fn is_mock(&self) -> bool {
        false
    }
}

pub struct MockProvider {
    tick: u64,
    zombie_tracker: ZombieTracker,
}

impl Default for MockProvider {
    fn default() -> Self {
        Self::new(256)
    }
}

impl MockProvider {
    pub fn new(zombie_min_mib: u64) -> Self {
        Self {
            tick: 0,
            zombie_tracker: ZombieTracker::new(zombie_min_mib, 6),
        }
    }
}

impl TelemetryProvider for MockProvider {
    fn is_mock(&self) -> bool {
        true
    }

    fn collect(&mut self) -> Result<TelemetrySnapshot, String> {
        let t = self.tick;
        self.tick = self.tick.wrapping_add(1);

        let wave = ((t % 12) as i64 - 6).unsigned_abs();
        let total = 6141 * MIB;
        let ollama_vram = (3240 + wave * 60) * MIB;
        let zombie_py_vram = 1120 * MIB;
        let dwm_vram = 560 * MIB;
        let brave_vram = 210 * MIB;
        let discord_vram = 190 * MIB;
        let used = ollama_vram + zombie_py_vram + dwm_vram + brave_vram + discord_vram;
        let free = total.saturating_sub(used);

        let mut processes = vec![
            VramProcess {
                pid: 4120,
                name: "ollama.exe".to_string(),
                exe_path: "C:\\Tools\\Ollama\\ollama.exe".to_string(),
                dedicated_vram_bytes: ollama_vram,
                shared_vram_bytes: 180 * MIB,
                host_ram_bytes: 1840 * MIB,
                cpu_pct: 22.5 + (wave as f32 * 2.1),
                role: ProcessRole::LlmMl,
                is_protected: false,
                idle_ticks: 0,
                is_zombie: false,
            },
            VramProcess {
                pid: 9844,
                name: "python.exe".to_string(),
                exe_path: "C:\\Python310\\python.exe".to_string(),
                dedicated_vram_bytes: zombie_py_vram,
                shared_vram_bytes: 96 * MIB,
                host_ram_bytes: 910 * MIB,
                cpu_pct: 0.1,
                role: ProcessRole::LlmMl,
                is_protected: false,
                idle_ticks: 0,
                is_zombie: false,
            },
            VramProcess {
                pid: 1988,
                name: "dwm.exe".to_string(),
                exe_path: "C:\\Windows\\System32\\dwm.exe".to_string(),
                dedicated_vram_bytes: dwm_vram,
                shared_vram_bytes: 64 * MIB,
                host_ram_bytes: 210 * MIB,
                cpu_pct: 1.4,
                role: ProcessRole::Desktop,
                is_protected: true,
                idle_ticks: 0,
                is_zombie: false,
            },
            VramProcess {
                pid: 5652,
                name: "brave.exe".to_string(),
                exe_path: "C:\\Program Files\\BraveSoftware\\Brave-Browser\\brave.exe".to_string(),
                dedicated_vram_bytes: brave_vram,
                shared_vram_bytes: 32 * MIB,
                host_ram_bytes: 680 * MIB,
                cpu_pct: 3.2,
                role: ProcessRole::Browser,
                is_protected: false,
                idle_ticks: 0,
                is_zombie: false,
            },
            VramProcess {
                pid: 5840,
                name: "Discord.exe".to_string(),
                exe_path: "C:\\Apps\\Discord\\Discord.exe".to_string(),
                dedicated_vram_bytes: discord_vram,
                shared_vram_bytes: 24 * MIB,
                host_ram_bytes: 490 * MIB,
                cpu_pct: 1.8,
                role: ProcessRole::App,
                is_protected: false,
                idle_ticks: 0,
                is_zombie: false,
            },
        ];

        self.zombie_tracker.update(&mut processes);

        let gpu = GpuMetrics {
            index: 0,
            name: "NVIDIA GeForce RTX 4050 Laptop GPU (MOCK)".to_string(),
            driver_version: "617.42".to_string(),
            vram_total_bytes: total,
            vram_used_bytes: used,
            vram_free_bytes: free,
            temp_c: Some(58 + (wave as u32 * 3)),
            power_mw: Some(32_500 + (wave as u32 * 4_500)),
            power_limit_mw: Some(75_000),
            gpu_util_pct: Some(42 + (wave as u32 * 7)),
            mem_util_pct: Some(36 + (wave as u32 * 5)),
            sm_clock_mhz: Some(2190 + (wave as u32 * 45)),
            mem_clock_mhz: Some(8001),
            fan_pct: None,
            pstate: Some("P0".to_string()),
        };

        Ok(TelemetrySnapshot {
            timestamp_unix_ms: now_unix_ms(),
            gpus: vec![gpu],
            processes,
            source_note: "mock simulator (no GPU queried)".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_process_roles_accurately() {
        assert_eq!(
            ProcessRole::classify("ollama.exe", "C:\\ollama\\ollama.exe"),
            ProcessRole::LlmMl
        );
        assert_eq!(
            ProcessRole::classify("python.exe", "C:\\py\\python.exe"),
            ProcessRole::LlmMl
        );
        assert_eq!(
            ProcessRole::classify("dwm.exe", "C:\\Windows\\System32\\dwm.exe"),
            ProcessRole::Desktop
        );
        assert_eq!(
            ProcessRole::classify("brave.exe", "C:\\Program Files\\brave.exe"),
            ProcessRole::Browser
        );
        assert_eq!(
            ProcessRole::classify("Discord.exe", "C:\\Apps\\Discord.exe"),
            ProcessRole::App
        );
        assert_eq!(ProcessRole::classify("System", ""), ProcessRole::Desktop);
        assert_eq!(ProcessRole::classify("services.exe", ""), ProcessRole::Desktop);
    }

    #[test]
    fn protects_critical_windows_processes() {
        assert!(is_protected_process(0, "System"));
        assert!(is_protected_process(4, "System"));
        assert!(is_protected_process(1988, "dwm.exe"));
        assert!(is_protected_process(7860, "Explorer.EXE"));
        assert!(!is_protected_process(9844, "python.exe"));
        assert!(!is_protected_process(4120, "ollama.exe"));
    }

    #[test]
    fn zombie_tracker_flags_idle_high_vram_non_protected_process() {
        let mut tracker = ZombieTracker::new(256, 3);
        let mut procs = vec![
            VramProcess {
                pid: 9001,
                name: "python.exe".to_string(),
                exe_path: String::new(),
                dedicated_vram_bytes: 512 * MIB,
                shared_vram_bytes: 0,
                host_ram_bytes: 0,
                cpu_pct: 0.2,
                role: ProcessRole::LlmMl,
                is_protected: false,
                idle_ticks: 0,
                is_zombie: false,
            },
            VramProcess {
                pid: 1988,
                name: "dwm.exe".to_string(),
                exe_path: String::new(),
                dedicated_vram_bytes: 600 * MIB,
                shared_vram_bytes: 0,
                host_ram_bytes: 0,
                cpu_pct: 0.1,
                role: ProcessRole::Desktop,
                is_protected: true,
                idle_ticks: 0,
                is_zombie: false,
            },
        ];

        tracker.update(&mut procs);
        assert!(!procs[0].is_zombie);
        tracker.update(&mut procs);
        assert!(!procs[0].is_zombie);
        tracker.update(&mut procs);
        assert!(procs[0].is_zombie);
        assert!(!procs[1].is_zombie);

        procs[0].cpu_pct = 12.0;
        tracker.update(&mut procs);
        assert!(!procs[0].is_zombie);
        assert_eq!(procs[0].idle_ticks, 0);
    }

    #[test]
    fn mock_provider_is_deterministic_and_populated() {
        let mut mock = MockProvider::new(256);
        let s1 = mock.collect().expect("mock collect 1");
        assert!(mock.is_mock());
        assert_eq!(s1.gpus.len(), 1);
        assert_eq!(s1.gpus[0].vram_total_mib(), 6141);
        assert!(s1.processes.len() >= 4);
        assert!(s1.gpus[0].vram_used_bytes > 0);
        for _ in 0..6 {
            let _ = mock.collect().expect("mock tick");
        }
        let s7 = mock.collect().expect("mock collect 7");
        assert!(s7.processes.iter().any(|p| p.pid == 9844 && p.is_zombie));
    }
}
