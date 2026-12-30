use crate::telemetry::{MIB, TelemetrySnapshot};

#[derive(Debug, Clone)]
pub struct AlertConfig {
    pub warn_pct: f64,
    pub crit_pct: f64,
    pub min_free_crit_mib: u64,
    pub temp_warn_c: u32,
    pub temp_crit_c: u32,
    pub zombie_min_mib: u64,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            warn_pct: 80.0,
            crit_pct: 92.0,
            min_free_crit_mib: 400,
            temp_warn_c: 83,
            temp_crit_c: 87,
            zombie_min_mib: 256,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlertLevel {
    Ok,
    Warn,
    Critical,
}

impl AlertLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Critical => "CRITICAL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub level: AlertLevel,
    pub kind: &'static str,
    pub message: String,
}

pub fn max_alert_level(alerts: &[Alert]) -> AlertLevel {
    alerts
        .iter()
        .map(|a| a.level)
        .max()
        .unwrap_or(AlertLevel::Ok)
}

pub fn evaluate_alerts(snapshot: &TelemetrySnapshot, config: &AlertConfig) -> Vec<Alert> {
    let mut alerts = Vec::new();

    for gpu in &snapshot.gpus {
        let pct = gpu.vram_used_pct();
        let free_mib = gpu.vram_free_mib();

        if pct >= config.crit_pct || free_mib < config.min_free_crit_mib {
            alerts.push(Alert {
                level: AlertLevel::Critical,
                kind: "vram_oom_risk",
                message: format!(
                    "GPU {} VRAM {:.1}% ({} MiB free) - OOM risk!",
                    gpu.index, pct, free_mib
                ),
            });
        } else if pct >= config.warn_pct {
            alerts.push(Alert {
                level: AlertLevel::Warn,
                kind: "vram_high",
                message: format!(
                    "GPU {} VRAM {:.1}% ({} MiB free) - approaching limit",
                    gpu.index, pct, free_mib
                ),
            });
        }

        if let Some(temp) = gpu.temp_c {
            if temp >= config.temp_crit_c {
                alerts.push(Alert {
                    level: AlertLevel::Critical,
                    kind: "thermal_critical",
                    message: format!(
                        "GPU {} temp {temp}C >= {}C - thermal throttling risk",
                        gpu.index, config.temp_crit_c
                    ),
                });
            } else if temp >= config.temp_warn_c {
                alerts.push(Alert {
                    level: AlertLevel::Warn,
                    kind: "thermal_high",
                    message: format!("GPU {} temp {temp}C >= {}C", gpu.index, config.temp_warn_c),
                });
            }
        }
    }

    for p in &snapshot.processes {
        if p.is_zombie && p.dedicated_vram_bytes >= config.zombie_min_mib.saturating_mul(MIB) {
            alerts.push(Alert {
                level: AlertLevel::Warn,
                kind: "zombie_vram",
                message: format!(
                    "Idle PID {} ({}) holding {:.0} MiB VRAM",
                    p.pid,
                    p.name,
                    p.dedicated_mib()
                ),
            });
        }
    }

    alerts
}

pub fn llm_headroom_hint(free_mib: u64) -> &'static str {
    if free_mib >= 5200 {
        "7B-8B Q4_K_M fits comfortably"
    } else if free_mib >= 3600 {
        "3B-4B Q4_K_M or 7B partial offload"
    } else if free_mib >= 1800 {
        "1.5B-3B Q4_K_M / small embedder"
    } else {
        "Tight headroom - OOM risk on LLM load"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{GpuMetrics, ProcessRole, VramProcess};

    fn make_gpu(used_mib: u64, total_mib: u64, temp_c: Option<u32>) -> GpuMetrics {
        GpuMetrics {
            index: 0,
            name: "RTX 4050".to_string(),
            driver_version: "617.42".to_string(),
            vram_total_bytes: total_mib * MIB,
            vram_used_bytes: used_mib * MIB,
            vram_free_bytes: total_mib.saturating_sub(used_mib) * MIB,
            temp_c,
            power_mw: None,
            power_limit_mw: None,
            gpu_util_pct: None,
            mem_util_pct: None,
            sm_clock_mhz: None,
            mem_clock_mhz: None,
            fan_pct: None,
            pstate: None,
        }
    }

    #[test]
    fn evaluates_ok_warn_and_critical_vram_and_temp() {
        let cfg = AlertConfig::default();

        let ok_snap = TelemetrySnapshot {
            timestamp_unix_ms: 0,
            gpus: vec![make_gpu(2000, 6141, Some(52))],
            processes: vec![],
            source_note: String::new(),
        };
        assert_eq!(max_alert_level(&evaluate_alerts(&ok_snap, &cfg)), AlertLevel::Ok);

        let warn_snap = TelemetrySnapshot {
            timestamp_unix_ms: 0,
            gpus: vec![make_gpu(5100, 6141, Some(84))],
            processes: vec![],
            source_note: String::new(),
        };
        let warn_alerts = evaluate_alerts(&warn_snap, &cfg);
        assert_eq!(max_alert_level(&warn_alerts), AlertLevel::Warn);
        assert_eq!(warn_alerts.len(), 2);

        let crit_snap = TelemetrySnapshot {
            timestamp_unix_ms: 0,
            gpus: vec![make_gpu(5800, 6141, Some(88))],
            processes: vec![VramProcess {
                pid: 42,
                name: "python.exe".to_string(),
                exe_path: String::new(),
                dedicated_vram_bytes: 512 * MIB,
                shared_vram_bytes: 0,
                host_ram_bytes: 0,
                cpu_pct: 0.0,
                role: ProcessRole::LlmMl,
                is_protected: false,
                idle_ticks: 10,
                is_zombie: true,
            }],
            source_note: String::new(),
        };
        let crit_alerts = evaluate_alerts(&crit_snap, &cfg);
        assert_eq!(max_alert_level(&crit_alerts), AlertLevel::Critical);
        assert!(crit_alerts.iter().any(|a| a.kind == "vram_oom_risk"));
        assert!(crit_alerts.iter().any(|a| a.kind == "thermal_critical"));
        assert!(crit_alerts.iter().any(|a| a.kind == "zombie_vram"));
    }

    #[test]
    fn llm_headroom_hint_ranges() {
        assert_eq!(llm_headroom_hint(5500), "7B-8B Q4_K_M fits comfortably");
        assert_eq!(llm_headroom_hint(4500), "3B-4B Q4_K_M or 7B partial offload");
        assert_eq!(llm_headroom_hint(2400), "1.5B-3B Q4_K_M / small embedder");
        assert_eq!(llm_headroom_hint(900), "Tight headroom - OOM risk on LLM load");
    }
}
