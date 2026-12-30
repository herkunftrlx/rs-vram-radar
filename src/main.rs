use std::env;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use rs_vram_radar::alerts::{AlertConfig, AlertLevel, evaluate_alerts, llm_headroom_hint, max_alert_level};
use rs_vram_radar::app::{AppState, SortBy};
use rs_vram_radar::json::snapshot_to_json;
use rs_vram_radar::nvml_provider::NvmlProvider;
use rs_vram_radar::telemetry::{MockProvider, TelemetryProvider, TelemetrySnapshot, format_mib};
use rs_vram_radar::ui;

struct CliArgs {
    once: bool,
    json: bool,
    mock: bool,
    bell: bool,
    interval_ms: u64,
    alert_config: AlertConfig,
}

fn parse_args() -> Result<Option<CliArgs>, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    parse_args_from(&args)
}

fn parse_args_from(args: &[String]) -> Result<Option<CliArgs>, String> {
    let mut cfg = CliArgs {
        once: false,
        json: false,
        mock: false,
        bell: false,
        interval_ms: 500,
        alert_config: AlertConfig::default(),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--once" => cfg.once = true,
            "--json" => cfg.json = true,
            "--mock" => cfg.mock = true,
            "--bell" => cfg.bell = true,
            "--help" | "-h" => {
                print_help();
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("rs-vram-radar {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--interval-ms" => {
                i += 1;
                let v = args.get(i).ok_or("--interval-ms requires a number")?;
                let ms = v
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --interval-ms: {v}"))?;
                if ms < 100 {
                    return Err(format!("--interval-ms must be >= 100 (got {ms})"));
                }
                cfg.interval_ms = ms;
            }
            "--warn-pct" => {
                i += 1;
                let v = args.get(i).ok_or("--warn-pct requires a number")?;
                let pct = v
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --warn-pct: {v}"))?;
                if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
                    return Err(format!("--warn-pct must be between 0 and 100 (got {v})"));
                }
                cfg.alert_config.warn_pct = pct;
            }
            "--crit-pct" => {
                i += 1;
                let v = args.get(i).ok_or("--crit-pct requires a number")?;
                let pct = v
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --crit-pct: {v}"))?;
                if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
                    return Err(format!("--crit-pct must be between 0 and 100 (got {v})"));
                }
                cfg.alert_config.crit_pct = pct;
            }
            "--temp-warn" => {
                i += 1;
                let v = args.get(i).ok_or("--temp-warn requires an integer")?;
                let temp = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --temp-warn: {v}"))?;
                if !(1..=150).contains(&temp) {
                    return Err(format!("--temp-warn must be between 1 and 150 (got {temp})"));
                }
                cfg.alert_config.temp_warn_c = temp;
            }
            "--temp-crit" => {
                i += 1;
                let v = args.get(i).ok_or("--temp-crit requires an integer")?;
                let temp = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --temp-crit: {v}"))?;
                if !(1..=150).contains(&temp) {
                    return Err(format!("--temp-crit must be between 1 and 150 (got {temp})"));
                }
                cfg.alert_config.temp_crit_c = temp;
            }
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
        i += 1;
    }

    if cfg.alert_config.warn_pct > cfg.alert_config.crit_pct {
        return Err(format!(
            "--warn-pct ({}) must be <= --crit-pct ({})",
            cfg.alert_config.warn_pct, cfg.alert_config.crit_pct
        ));
    }
    if cfg.alert_config.temp_warn_c > cfg.alert_config.temp_crit_c {
        return Err(format!(
            "--temp-warn ({}) must be <= --temp-crit ({})",
            cfg.alert_config.temp_warn_c, cfg.alert_config.temp_crit_c
        ));
    }

    Ok(Some(cfg))
}

fn print_help() {
    println!(
        "rs-vram-radar {} — NVIDIA RTX GPU & local LLM VRAM telemetry TUI/CLI\n\
         \n\
         USAGE:\n\
           rs-vram-radar [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --once              Print a single text snapshot and exit\n\
           --json              Print a single JSON snapshot and exit\n\
           --mock              Use deterministic mock GPU telemetry (no NVIDIA required)\n\
           --interval-ms <N>   Refresh interval in ms (default: 500, min: 100)\n\
           --warn-pct <F>      VRAM warning threshold %% (default: 80)\n\
           --crit-pct <F>      VRAM critical threshold %% (default: 92)\n\
           --temp-warn <N>     Temperature warning in C (default: 83)\n\
           --temp-crit <N>     Temperature critical in C (default: 87)\n\
           --bell              Ring terminal bell on Critical alert transition\n\
           -h, --help          Show this help\n\
           -V, --version       Show version\n\
         \n\
         EXIT CODES (--once / --json):\n\
           0  OK or WARN\n\
           2  CRITICAL alert detected (OOM or thermal risk)",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_text_snapshot(snapshot: &TelemetrySnapshot, alert_config: &AlertConfig) -> AlertLevel {
    let alerts = evaluate_alerts(snapshot, alert_config);
    let level = max_alert_level(&alerts);

    println!(
        "rs-vram-radar | status={} | source={}",
        level.as_str(),
        snapshot.source_note
    );
    for g in &snapshot.gpus {
        let temp = g
            .temp_c
            .map(|t| format!("{t}C"))
            .unwrap_or_else(|| "N/A".to_string());
        let pwr = g
            .power_watts()
            .map(|w| format!("{w:.1}W"))
            .unwrap_or_else(|| "N/A".to_string());
        let util = g
            .gpu_util_pct
            .map(|u| format!("{u}%"))
            .unwrap_or_else(|| "N/A".to_string());
        let sm = g
            .sm_clock_mhz
            .map(|c| format!("{c}MHz"))
            .unwrap_or_else(|| "N/A".to_string());
        let mem = g
            .mem_clock_mhz
            .map(|c| format!("{c}MHz"))
            .unwrap_or_else(|| "N/A".to_string());
        println!(
            "GPU {}: {} (driver {}) | VRAM {} / {} MiB ({:.1}%, {} MiB free) | Util {} | Temp {} | Pwr {} | Clocks SM {} / Mem {}",
            g.index,
            g.name,
            g.driver_version,
            g.vram_used_mib(),
            g.vram_total_mib(),
            g.vram_used_pct(),
            g.vram_free_mib(),
            util,
            temp,
            pwr,
            sm,
            mem
        );
        println!("  LLM Headroom: {}", llm_headroom_hint(g.vram_free_mib()));
    }

    if !snapshot.processes.is_empty() {
        println!("\nPID       Process                    Role      Dedicated       Shared          RAM         CPU%");
        for p in snapshot.processes.iter().take(20) {
            let flag = if p.is_zombie {
                " [ZOMBIE]"
            } else if p.is_protected {
                " [SYS]"
            } else {
                ""
            };
            println!(
                "{:<9} {:<26} {:<9} {:<15} {:<15} {:<11} {:>5.1}{flag}",
                p.pid,
                truncate(&p.name, 26),
                p.role.as_str(),
                format_mib(p.dedicated_vram_bytes),
                format_mib(p.shared_vram_bytes),
                format_mib(p.host_ram_bytes),
                p.cpu_pct
            );
        }
    }

    if !alerts.is_empty() {
        println!("\nAlerts:");
        for a in &alerts {
            println!("  [{}] {}: {}", a.level.as_str(), a.kind, a.message);
        }
    }

    level
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 3 {
        let short: String = s.chars().take(max_chars - 3).collect();
        format!("{short}...")
    } else {
        collected
    }
}

fn run_tui(provider: &mut dyn TelemetryProvider, args: CliArgs) -> Result<(), String> {
    let first = provider.collect()?;
    let mut app = AppState::new(first, args.alert_config, args.bell);

    enable_raw_mode().map_err(|e| format!("enable_raw_mode failed: {e}"))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| format!("EnterAlternateScreen failed: {e}"))?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(|e| format!("Terminal init failed: {e}"))?;

    let tick_rate = Duration::from_millis(args.interval_ms);
    let mut last_tick = Instant::now();
    let is_mock = provider.is_mock();

    let result = (|| -> Result<(), String> {
        while !app.should_quit {
            terminal
                .draw(|f| ui::draw(f, &mut app))
                .map_err(|e| format!("draw failed: {e}"))?;

            let timeout = tick_rate
                .checked_sub(last_tick.elapsed())
                .unwrap_or(Duration::from_millis(10));
            if event::poll(timeout).map_err(|e| format!("poll failed: {e}"))?
                && let Event::Key(key) = event::read().map_err(|e| format!("read failed: {e}"))?
                && key.kind == KeyEventKind::Press
            {
                handle_key(&mut app, key.code, key.modifiers, is_mock);
            }

            if last_tick.elapsed() >= tick_rate {
                match provider.collect() {
                    Ok(snap) => {
                        if app.ingest(snap) {
                            print!("\x07");
                        }
                    }
                    Err(e) => app.set_status(format!("Telemetry error: {e}")),
                }
                last_tick = Instant::now();
            }
        }
        Ok(())
    })();

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    result
}

fn handle_key(app: &mut AppState, code: KeyCode, modifiers: KeyModifiers, is_mock: bool) {
    if app.kill_confirm.is_some() {
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => app.confirm_kill(is_mock),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                app.kill_confirm = None;
                app.set_status("Termination cancelled".to_string());
            }
            _ => {}
        }
        return;
    }

    if app.is_filtering {
        match code {
            KeyCode::Enter => app.is_filtering = false,
            KeyCode::Esc => {
                app.filter.clear();
                app.is_filtering = false;
                app.rebuild_visible_processes();
            }
            KeyCode::Backspace => {
                app.filter.pop();
                app.rebuild_visible_processes();
            }
            KeyCode::Char(c) => {
                app.filter.push(c);
                app.rebuild_visible_processes();
            }
            _ => {}
        }
        return;
    }

    match code {
        KeyCode::Char('q') | KeyCode::Esc => app.should_quit = true,
        KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => app.should_quit = true,
        KeyCode::Up | KeyCode::Char('k') => app.move_selection(-1),
        KeyCode::Down | KeyCode::Char('j') => app.move_selection(1),
        KeyCode::PageUp => app.move_selection(-10),
        KeyCode::PageDown => app.move_selection(10),
        KeyCode::Char('v') => {
            app.sort_by = SortBy::Vram;
            app.rebuild_visible_processes();
        }
        KeyCode::Char('s') => {
            app.sort_by = SortBy::Shared;
            app.rebuild_visible_processes();
        }
        KeyCode::Char('r') => {
            app.sort_by = SortBy::Ram;
            app.rebuild_visible_processes();
        }
        KeyCode::Char('p') => {
            app.sort_by = SortBy::Pid;
            app.rebuild_visible_processes();
        }
        KeyCode::Char('n') => {
            app.sort_by = SortBy::Name;
            app.rebuild_visible_processes();
        }
        KeyCode::Char('/') => app.is_filtering = true,
        KeyCode::Char('z') => {
            app.only_llm_or_zombie = !app.only_llm_or_zombie;
            app.rebuild_visible_processes();
        }
        KeyCode::Char(' ') => app.paused = !app.paused,
        KeyCode::Char('K') | KeyCode::Delete => app.request_kill_selected(),
        _ => {}
    }
}

fn main() {
    let args = match parse_args() {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };

    let mut provider: Box<dyn TelemetryProvider> = if args.mock {
        Box::new(MockProvider::new(args.alert_config.zombie_min_mib))
    } else {
        match NvmlProvider::new(args.alert_config.zombie_min_mib, 6) {
            Ok(p) => Box::new(p),
            Err(e) => {
                eprintln!("error: {e}\nTip: run with --mock to preview without NVIDIA drivers.");
                std::process::exit(1);
            }
        }
    };

    if args.json {
        match provider.collect() {
            Ok(snap) => {
                let alerts = evaluate_alerts(&snap, &args.alert_config);
                let level = max_alert_level(&alerts);
                println!("{}", snapshot_to_json(&snap, &alerts));
                if level == AlertLevel::Critical {
                    std::process::exit(2);
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if args.once {
        match provider.collect() {
            Ok(snap) => {
                let level = print_text_snapshot(&snap, &args.alert_config);
                if level == AlertLevel::Critical {
                    std::process::exit(2);
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Err(e) = run_tui(provider.as_mut(), args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn rejects_invalid_and_inverted_cli_thresholds() {
        assert!(parse_args_from(&s(&["--warn-pct", "95", "--crit-pct", "80"])).is_err());
        assert!(parse_args_from(&s(&["--warn-pct", "NaN"])).is_err());
        assert!(parse_args_from(&s(&["--warn-pct", "-10"])).is_err());
        assert!(parse_args_from(&s(&["--crit-pct", "105"])).is_err());
        assert!(parse_args_from(&s(&["--temp-warn", "90", "--temp-crit", "80"])).is_err());
        assert!(parse_args_from(&s(&["--temp-warn", "0"])).is_err());
        assert!(parse_args_from(&s(&["--interval-ms", "0"])).is_err());
        assert!(parse_args_from(&s(&["--interval-ms", "50"])).is_err());

        let valid = parse_args_from(&s(&["--mock", "--once", "--warn-pct", "50", "--crit-pct", "60", "--interval-ms", "250"]))
            .expect("valid args")
            .expect("some args");
        assert!(valid.mock && valid.once);
        assert_eq!(valid.interval_ms, 250);
    }
}
