use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Sparkline, Table, Wrap,
};

use crate::alerts::{AlertLevel, llm_headroom_hint, max_alert_level};
use crate::app::AppState;
use crate::telemetry::{ProcessRole, format_mib};

pub fn draw(frame: &mut Frame, app: &mut AppState) {
    let area = frame.area();
    let has_banner = !app.alerts.is_empty();

    let mut constraints = vec![
        Constraint::Length(3),
        Constraint::Length(6),
    ];
    if has_banner {
        constraints.push(Constraint::Length(2));
    }
    constraints.push(Constraint::Min(8));
    constraints.push(Constraint::Length(2));

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let mut cursor = 0;
    draw_header(frame, chunks[cursor], app);
    cursor += 1;
    draw_telemetry_cards(frame, chunks[cursor], app);
    cursor += 1;
    if has_banner {
        draw_alert_banner(frame, chunks[cursor], app);
        cursor += 1;
    }
    draw_process_table(frame, chunks[cursor], app);
    cursor += 1;
    draw_footer(frame, chunks[cursor], app);

    if let Some(confirm) = &app.kill_confirm {
        draw_kill_modal(frame, area, confirm.pid, &confirm.name, confirm.dedicated_mib);
    }
}

fn draw_header(frame: &mut Frame, area: Rect, app: &AppState) {
    let level = max_alert_level(&app.alerts);
    let badge_color = match level {
        AlertLevel::Ok => Color::Green,
        AlertLevel::Warn => Color::Yellow,
        AlertLevel::Critical => Color::Red,
    };

    let (title_text, driver, pstate, hint) = if let Some(gpu) = app.snapshot.gpus.first() {
        (
            gpu.name.as_str(),
            gpu.driver_version.as_str(),
            gpu.pstate.as_deref().unwrap_or("N/A"),
            llm_headroom_hint(gpu.vram_free_mib()),
        )
    } else {
        ("No NVIDIA GPU detected", "N/A", "N/A", "N/A")
    };

    let pause_tag = if app.paused { " [PAUSED]" } else { "" };
    let line = Line::from(vec![
        Span::styled(
            " rs-vram-radar ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("| {title_text} | Driver {driver} | {pstate}{pause_tag} | ")),
        Span::styled(
            format!(" {} ", level.as_str()),
            Style::default()
                .fg(Color::Black)
                .bg(badge_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(hint, Style::default().fg(Color::Gray)),
    ]);

    let block = Block::default().borders(Borders::ALL).title("GPU & LLM Headroom");
    frame.render_widget(Paragraph::new(line).block(block), area);
}

fn draw_telemetry_cards(frame: &mut Frame, area: Rect, app: &AppState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Percentage(22),
            Constraint::Percentage(22),
            Constraint::Percentage(22),
        ])
        .split(area);

    let gpu = app.snapshot.gpus.first();

    // VRAM Gauge + Sparkline
    let vram_pct = gpu.map(|g| g.vram_used_pct()).unwrap_or(0.0);
    let vram_color = if vram_pct >= app.alert_config.crit_pct {
        Color::Red
    } else if vram_pct >= app.alert_config.warn_pct {
        Color::Yellow
    } else {
        Color::Cyan
    };
    let vram_label = gpu
        .map(|g| {
            format!(
                "{} / {} MiB ({:.1}%)",
                g.vram_used_mib(),
                g.vram_total_mib(),
                vram_pct
            )
        })
        .unwrap_or_else(|| "N/A".to_string());
    let vram_block = Block::default().borders(Borders::ALL).title("VRAM");
    let vram_inner = vram_block.inner(cols[0]);
    frame.render_widget(vram_block, cols[0]);
    let vram_split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(vram_inner);
    frame.render_widget(
        Gauge::default()
            .gauge_style(Style::default().fg(vram_color))
            .ratio((vram_pct / 100.0).clamp(0.0, 1.0))
            .label(vram_label),
        vram_split[0],
    );
    let vram_data: Vec<u64> = app.vram_history.iter().copied().collect();
    frame.render_widget(
        Sparkline::default()
            .data(&vram_data)
            .max(100)
            .style(Style::default().fg(vram_color)),
        vram_split[1],
    );

    // GPU Util
    let util_val = gpu.and_then(|g| g.gpu_util_pct).unwrap_or(0);
    let mem_util = gpu
        .and_then(|g| g.mem_util_pct)
        .map(|v| format!("Mem {v}%"))
        .unwrap_or_else(|| "Mem N/A".to_string());
    let util_block = Block::default()
        .borders(Borders::ALL)
        .title(format!("Util {util_val}% ({mem_util})"));
    let util_data: Vec<u64> = app.util_history.iter().copied().collect();
    frame.render_widget(
        Sparkline::default()
            .block(util_block)
            .data(&util_data)
            .max(100)
            .style(Style::default().fg(Color::Green)),
        cols[1],
    );

    // Temp
    let temp_val = gpu.and_then(|g| g.temp_c);
    let temp_color = match temp_val {
        Some(t) if t >= app.alert_config.temp_crit_c => Color::Red,
        Some(t) if t >= app.alert_config.temp_warn_c => Color::Yellow,
        _ => Color::Magenta,
    };
    let temp_title = temp_val
        .map(|t| format!("Temp {t}C"))
        .unwrap_or_else(|| "Temp N/A".to_string());
    let temp_data: Vec<u64> = app.temp_history.iter().copied().collect();
    frame.render_widget(
        Sparkline::default()
            .block(Block::default().borders(Borders::ALL).title(temp_title))
            .data(&temp_data)
            .max(100)
            .style(Style::default().fg(temp_color)),
        cols[2],
    );

    // Power & Clocks
    let power_str = gpu
        .and_then(|g| g.power_watts())
        .map(|w| format!("{w:.1}W"))
        .unwrap_or_else(|| "N/A".to_string());
    let sm_str = gpu
        .and_then(|g| g.sm_clock_mhz)
        .map(|c| format!("{c}MHz"))
        .unwrap_or_else(|| "N/A".to_string());
    let power_data: Vec<u64> = app.power_history.iter().copied().collect();
    let max_hist_power = power_data.iter().copied().max().unwrap_or(0);
    let power_limit_w = gpu
        .and_then(|g| g.power_limit_watts())
        .map(|w| w.ceil() as u64)
        .unwrap_or(0);
    let power_max = power_limit_w.max(max_hist_power).max(60);
    frame.render_widget(
        Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!("Pwr {power_str} | SM {sm_str}")),
            )
            .data(&power_data)
            .max(power_max)
            .style(Style::default().fg(Color::LightBlue)),
        cols[3],
    );
}

fn draw_alert_banner(frame: &mut Frame, area: Rect, app: &AppState) {
    let level = max_alert_level(&app.alerts);
    let fg = match level {
        AlertLevel::Critical => Color::Red,
        AlertLevel::Warn => Color::Yellow,
        AlertLevel::Ok => Color::Green,
    };
    let text = app
        .alerts
        .iter()
        .map(|a| a.message.as_str())
        .collect::<Vec<_>>()
        .join("  |  ");
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("ALERT: {text}"),
            Style::default().fg(fg).add_modifier(Modifier::BOLD),
        ))
        .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_process_table(frame: &mut Frame, area: Rect, app: &mut AppState) {
    let header_cells = [
        "PID",
        "Process",
        "Role",
        "Dedicated VRAM",
        "Shared VRAM",
        "Host RAM",
        "CPU%",
        "Flag",
    ]
    .iter()
    .map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header = Row::new(header_cells).height(1);

    let rows = app.visible_processes.iter().map(|p| {
        let role_color = match p.role {
            ProcessRole::LlmMl => Color::LightMagenta,
            ProcessRole::Desktop => Color::Gray,
            ProcessRole::Browser => Color::LightBlue,
            ProcessRole::App => Color::White,
        };
        let flag = if p.is_zombie {
            "ZOMBIE"
        } else if p.is_protected {
            "SYS"
        } else {
            ""
        };
        let flag_style = if p.is_zombie {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        Row::new(vec![
            Cell::from(p.pid.to_string()),
            Cell::from(p.name.as_str()),
            Cell::from(p.role.as_str()).style(Style::default().fg(role_color)),
            Cell::from(format_mib(p.dedicated_vram_bytes)),
            Cell::from(format_mib(p.shared_vram_bytes)),
            Cell::from(format_mib(p.host_ram_bytes)),
            Cell::from(format!("{:.1}", p.cpu_pct)),
            Cell::from(flag).style(flag_style),
        ])
    });

    let widths = [
        Constraint::Length(8),
        Constraint::Min(22),
        Constraint::Length(9),
        Constraint::Length(15),
        Constraint::Length(13),
        Constraint::Length(12),
        Constraint::Length(7),
        Constraint::Length(8),
    ];

    let title = format!(
        "VRAM Processes ({}) | Sort: {} | Filter: {}{}",
        app.visible_processes.len(),
        app.sort_by.label(),
        if app.filter.is_empty() {
            "none"
        } else {
            app.filter.as_str()
        },
        if app.only_llm_or_zombie {
            " [LLM/ZOMBIE]"
        } else {
            ""
        }
    );

    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().borders(Borders::ALL).title(title))
        .row_highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    frame.render_stateful_widget(table, area, &mut app.table_state);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &AppState) {
    let text = if app.is_filtering {
        Line::from(vec![
            Span::styled("Filter: ", Style::default().fg(Color::Yellow)),
            Span::raw(&app.filter),
            Span::styled("  (Enter keep, Esc clear)", Style::default().fg(Color::DarkGray)),
        ])
    } else if let Some(msg) = app.active_status() {
        Line::from(Span::styled(msg, Style::default().fg(Color::Yellow)))
    } else {
        Line::from(vec![
            Span::styled(" ↑/↓ ", Style::default().fg(Color::Cyan)),
            Span::raw("Move "),
            Span::styled(" v/s/r/p/n ", Style::default().fg(Color::Cyan)),
            Span::raw("Sort "),
            Span::styled(" / ", Style::default().fg(Color::Cyan)),
            Span::raw("Filter "),
            Span::styled(" z ", Style::default().fg(Color::Cyan)),
            Span::raw("LLM/Zombie "),
            Span::styled(" Shift+K/Del ", Style::default().fg(Color::Red)),
            Span::raw("Kill "),
            Span::styled(" Space ", Style::default().fg(Color::Cyan)),
            Span::raw("Pause "),
            Span::styled(" q ", Style::default().fg(Color::Cyan)),
            Span::raw("Quit"),
        ])
    };
    frame.render_widget(Paragraph::new(text).alignment(Alignment::Left), area);
}

fn draw_kill_modal(frame: &mut Frame, area: Rect, pid: u32, name: &str, dedicated_mib: f64) {
    let width = 56u16.min(area.width);
    let height = 7u16.min(area.height);
    if width == 0 || height == 0 {
        return;
    }
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);

    frame.render_widget(Clear, popup);
    let text = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("Terminate {name} (PID {pid})?"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )),
        Line::from(format!("Dedicated VRAM held: {dedicated_mib:.0} MiB")),
        Line::from(""),
        Line::from("Press [y] to terminate, [n] or [Esc] to cancel."),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title("Confirm Process Termination");
    frame.render_widget(
        Paragraph::new(text)
            .alignment(Alignment::Center)
            .block(block),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alerts::AlertConfig;
    use crate::app::KillConfirm;
    use crate::telemetry::{MockProvider, TelemetryProvider};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn renders_without_panicking_across_terminal_sizes() {
        let mut mock = MockProvider::default();
        let mut snap = mock.collect().expect("mock");
        // Drive critical alert banner
        let mut app = AppState::new(
            snap.clone(),
            AlertConfig {
                warn_pct: 50.0,
                crit_pct: 60.0,
                ..AlertConfig::default()
            },
            false,
        );
        snap.gpus[0].power_mw = Some(145_000);
        app.ingest(snap);

        for (w, h) in [(120, 35), (40, 12), (12, 4)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test backend");
            terminal.draw(|f| draw(f, &mut app)).expect("draw normal");

            app.kill_confirm = Some(KillConfirm {
                pid: 9844,
                name: "python.exe".to_string(),
                dedicated_mib: 1120.0,
            });
            terminal.draw(|f| draw(f, &mut app)).expect("draw modal");
            app.kill_confirm = None;
        }
    }
}
