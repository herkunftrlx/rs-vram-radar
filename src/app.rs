use std::cmp::Ordering;
use std::collections::VecDeque;
use std::time::Instant;

use ratatui::widgets::TableState;
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::alerts::{Alert, AlertConfig, AlertLevel, evaluate_alerts, max_alert_level};
use crate::telemetry::{ProcessRole, TelemetrySnapshot, VramProcess};

pub const HISTORY_LEN: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Vram,
    Shared,
    Ram,
    Pid,
    Name,
}

impl SortBy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vram => "VRAM",
            Self::Shared => "Shared",
            Self::Ram => "RAM",
            Self::Pid => "PID",
            Self::Name => "Name",
        }
    }
}

#[derive(Debug, Clone)]
pub struct KillConfirm {
    pub pid: u32,
    pub name: String,
    pub dedicated_mib: f64,
}

pub struct AppState {
    pub snapshot: TelemetrySnapshot,
    pub alerts: Vec<Alert>,
    pub alert_config: AlertConfig,
    pub vram_history: VecDeque<u64>,
    pub util_history: VecDeque<u64>,
    pub temp_history: VecDeque<u64>,
    pub power_history: VecDeque<u64>,
    pub visible_processes: Vec<VramProcess>,
    pub table_state: TableState,
    pub sort_by: SortBy,
    pub filter: String,
    pub is_filtering: bool,
    pub only_llm_or_zombie: bool,
    pub paused: bool,
    pub bell: bool,
    pub kill_confirm: Option<KillConfirm>,
    pub status_msg: Option<(String, Instant)>,
    pub should_quit: bool,
    pub last_alert_level: AlertLevel,
    killer_sys: Option<System>,
}

impl AppState {
    pub fn new(snapshot: TelemetrySnapshot, alert_config: AlertConfig, bell: bool) -> Self {
        let mut state = Self {
            snapshot,
            alerts: Vec::new(),
            alert_config,
            vram_history: VecDeque::from(vec![0u64; HISTORY_LEN]),
            util_history: VecDeque::from(vec![0u64; HISTORY_LEN]),
            temp_history: VecDeque::from(vec![0u64; HISTORY_LEN]),
            power_history: VecDeque::from(vec![0u64; HISTORY_LEN]),
            visible_processes: Vec::new(),
            table_state: TableState::default(),
            sort_by: SortBy::Vram,
            filter: String::new(),
            is_filtering: false,
            only_llm_or_zombie: false,
            paused: false,
            bell,
            kill_confirm: None,
            status_msg: None,
            should_quit: false,
            last_alert_level: AlertLevel::Ok,
            killer_sys: None,
        };
        state.record_snapshot_metrics();
        state.rebuild_visible_processes();
        state
    }

    pub fn ingest(&mut self, snapshot: TelemetrySnapshot) -> bool {
        if self.paused {
            return false;
        }
        self.snapshot = snapshot;
        self.record_snapshot_metrics();
        self.rebuild_visible_processes();
        let level = max_alert_level(&self.alerts);
        let ring_bell = self.bell && level == AlertLevel::Critical && self.last_alert_level != AlertLevel::Critical;
        self.last_alert_level = level;
        ring_bell
    }

    fn record_snapshot_metrics(&mut self) {
        self.alerts = evaluate_alerts(&self.snapshot, &self.alert_config);
        if let Some(gpu) = self.snapshot.gpus.first() {
            push_capped(&mut self.vram_history, gpu.vram_used_pct().round() as u64);
            push_capped(&mut self.util_history, gpu.gpu_util_pct.unwrap_or(0) as u64);
            push_capped(&mut self.temp_history, gpu.temp_c.unwrap_or(0) as u64);
            push_capped(
                &mut self.power_history,
                gpu.power_mw.map(|m| (m / 1000) as u64).unwrap_or(0),
            );
        }
    }

    pub fn rebuild_visible_processes(&mut self) {
        let selected_pid = self
            .table_state
            .selected()
            .and_then(|i| self.visible_processes.get(i))
            .map(|p| p.pid);

        let filter_lower = self.filter.to_ascii_lowercase();
        let mut list: Vec<VramProcess> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| {
                if self.only_llm_or_zombie && p.role != ProcessRole::LlmMl && !p.is_zombie {
                    return false;
                }
                if !filter_lower.is_empty()
                    && !p.name.to_ascii_lowercase().contains(&filter_lower)
                    && !p.pid.to_string().contains(&filter_lower)
                {
                    return false;
                }
                true
            })
            .cloned()
            .collect();

        match self.sort_by {
            SortBy::Vram => list.sort_by(|a, b| {
                b.dedicated_vram_bytes
                    .cmp(&a.dedicated_vram_bytes)
                    .then_with(|| a.pid.cmp(&b.pid))
            }),
            SortBy::Shared => list.sort_by(|a, b| {
                b.shared_vram_bytes
                    .cmp(&a.shared_vram_bytes)
                    .then_with(|| a.pid.cmp(&b.pid))
            }),
            SortBy::Ram => list.sort_by(|a, b| {
                b.host_ram_bytes
                    .cmp(&a.host_ram_bytes)
                    .then_with(|| a.pid.cmp(&b.pid))
            }),
            SortBy::Pid => list.sort_by_key(|p| p.pid),
            SortBy::Name => list.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| Ordering::Equal)
            }),
        }

        self.visible_processes = list;
        if self.visible_processes.is_empty() {
            self.table_state.select(None);
        } else if let Some(pid) = selected_pid {
            let pos = self
                .visible_processes
                .iter()
                .position(|p| p.pid == pid)
                .unwrap_or(0);
            self.table_state.select(Some(pos));
        } else {
            self.table_state.select(Some(0));
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.visible_processes.is_empty() {
            self.table_state.select(None);
            return;
        }
        let len = self.visible_processes.len() as isize;
        let current = self.table_state.selected().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, len - 1) as usize;
        self.table_state.select(Some(next));
    }

    pub fn selected_process(&self) -> Option<&VramProcess> {
        self.table_state
            .selected()
            .and_then(|i| self.visible_processes.get(i))
    }

    pub fn request_kill_selected(&mut self) {
        let Some(proc) = self.selected_process().cloned() else {
            return;
        };
        if proc.is_protected {
            self.set_status(format!(
                "Blocked: {} (PID {}) is a protected Windows process",
                proc.name, proc.pid
            ));
            return;
        }
        let dedicated_mib = proc.dedicated_mib();
        self.kill_confirm = Some(KillConfirm {
            pid: proc.pid,
            name: proc.name,
            dedicated_mib,
        });
    }

    pub fn confirm_kill(&mut self, is_mock: bool) {
        let Some(target) = self.kill_confirm.take() else {
            return;
        };
        if is_mock {
            self.snapshot.processes.retain(|p| p.pid != target.pid);
            self.rebuild_visible_processes();
            self.set_status(format!(
                "[MOCK] Simulated stop for {} (PID {}) freeing {:.0} MiB",
                target.name, target.pid, target.dedicated_mib
            ));
            return;
        }

        if self.killer_sys.is_none() {
            match System::new() {
                Ok(sys) => self.killer_sys = Some(sys),
                Err(e) => {
                    self.set_status(format!("Kill failed (sysinfo init): {e}"));
                    return;
                }
            }
        }

        if let Some(sys) = self.killer_sys.as_mut() {
            let pid = Pid::from_u32(target.pid);
            sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
            if let Some(p) = sys.process(pid) {
                if p.kill() {
                    self.set_status(format!(
                        "Sent terminate to {} (PID {}, {:.0} MiB VRAM)",
                        target.name, target.pid, target.dedicated_mib
                    ));
                } else {
                    self.set_status(format!(
                        "Failed to terminate {} (PID {}) — access denied?",
                        target.name, target.pid
                    ));
                }
            } else {
                self.set_status(format!("PID {} already exited", target.pid));
            }
        }
    }

    pub fn set_status(&mut self, msg: String) {
        self.status_msg = Some((msg, Instant::now()));
    }

    pub fn active_status(&self) -> Option<&str> {
        self.status_msg.as_ref().and_then(|(msg, ts)| {
            if ts.elapsed().as_secs() < 5 {
                Some(msg.as_str())
            } else {
                None
            }
        })
    }
}

fn push_capped(deque: &mut VecDeque<u64>, val: u64) {
    deque.push_back(val);
    while deque.len() > HISTORY_LEN {
        deque.pop_front();
    }
}
