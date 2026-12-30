use crate::alerts::{Alert, llm_headroom_hint, max_alert_level};
use crate::telemetry::TelemetrySnapshot;

pub fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn opt_u32(v: Option<u32>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "null".to_string(),
    }
}

fn opt_str(v: Option<&str>) -> String {
    match v {
        Some(s) => format!("\"{}\"", escape_json(s)),
        None => "null".to_string(),
    }
}

pub fn snapshot_to_json(snapshot: &TelemetrySnapshot, alerts: &[Alert]) -> String {
    let status = max_alert_level(alerts).as_str();
    let mut out = String::with_capacity(2048);
    out.push_str("{\n");
    out.push_str(&format!(
        "  \"timestamp_unix_ms\": {},\n",
        snapshot.timestamp_unix_ms
    ));
    out.push_str(&format!("  \"status\": \"{status}\",\n"));
    out.push_str(&format!(
        "  \"source\": \"{}\",\n",
        escape_json(&snapshot.source_note)
    ));

    out.push_str("  \"gpus\": [\n");
    for (i, g) in snapshot.gpus.iter().enumerate() {
        let free_mib = g.vram_free_mib();
        out.push_str("    {\n");
        out.push_str(&format!("      \"index\": {},\n", g.index));
        out.push_str(&format!("      \"name\": \"{}\",\n", escape_json(&g.name)));
        out.push_str(&format!(
            "      \"driver_version\": \"{}\",\n",
            escape_json(&g.driver_version)
        ));
        out.push_str(&format!(
            "      \"vram_total_bytes\": {},\n",
            g.vram_total_bytes
        ));
        out.push_str(&format!(
            "      \"vram_used_bytes\": {},\n",
            g.vram_used_bytes
        ));
        out.push_str(&format!(
            "      \"vram_free_bytes\": {},\n",
            g.vram_free_bytes
        ));
        out.push_str(&format!(
            "      \"vram_used_pct\": {:.2},\n",
            g.vram_used_pct()
        ));
        out.push_str(&format!("      \"temp_c\": {},\n", opt_u32(g.temp_c)));
        out.push_str(&format!("      \"power_mw\": {},\n", opt_u32(g.power_mw)));
        out.push_str(&format!(
            "      \"power_limit_mw\": {},\n",
            opt_u32(g.power_limit_mw)
        ));
        out.push_str(&format!(
            "      \"gpu_util_pct\": {},\n",
            opt_u32(g.gpu_util_pct)
        ));
        out.push_str(&format!(
            "      \"mem_util_pct\": {},\n",
            opt_u32(g.mem_util_pct)
        ));
        out.push_str(&format!(
            "      \"sm_clock_mhz\": {},\n",
            opt_u32(g.sm_clock_mhz)
        ));
        out.push_str(&format!(
            "      \"mem_clock_mhz\": {},\n",
            opt_u32(g.mem_clock_mhz)
        ));
        out.push_str(&format!("      \"fan_pct\": {},\n", opt_u32(g.fan_pct)));
        out.push_str(&format!(
            "      \"pstate\": {},\n",
            opt_str(g.pstate.as_deref())
        ));
        out.push_str(&format!(
            "      \"llm_headroom_hint\": \"{}\"\n",
            escape_json(llm_headroom_hint(free_mib))
        ));
        out.push_str(if i + 1 < snapshot.gpus.len() {
            "    },\n"
        } else {
            "    }\n"
        });
    }
    out.push_str("  ],\n");

    out.push_str("  \"processes\": [\n");
    for (i, p) in snapshot.processes.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"pid\": {},\n", p.pid));
        out.push_str(&format!("      \"name\": \"{}\",\n", escape_json(&p.name)));
        out.push_str(&format!(
            "      \"exe_path\": \"{}\",\n",
            escape_json(&p.exe_path)
        ));
        out.push_str(&format!(
            "      \"dedicated_vram_bytes\": {},\n",
            p.dedicated_vram_bytes
        ));
        out.push_str(&format!(
            "      \"shared_vram_bytes\": {},\n",
            p.shared_vram_bytes
        ));
        out.push_str(&format!(
            "      \"host_ram_bytes\": {},\n",
            p.host_ram_bytes
        ));
        out.push_str(&format!("      \"cpu_pct\": {:.2},\n", p.cpu_pct));
        out.push_str(&format!("      \"role\": \"{}\",\n", p.role.as_str()));
        out.push_str(&format!("      \"is_protected\": {},\n", p.is_protected));
        out.push_str(&format!("      \"idle_ticks\": {},\n", p.idle_ticks));
        out.push_str(&format!("      \"is_zombie\": {}\n", p.is_zombie));
        out.push_str(if i + 1 < snapshot.processes.len() {
            "    },\n"
        } else {
            "    }\n"
        });
    }
    out.push_str("  ],\n");

    out.push_str("  \"alerts\": [\n");
    for (i, a) in alerts.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"level\": \"{}\",\n", a.level.as_str()));
        out.push_str(&format!("      \"kind\": \"{}\",\n", escape_json(a.kind)));
        out.push_str(&format!(
            "      \"message\": \"{}\"\n",
            escape_json(&a.message)
        ));
        out.push_str(if i + 1 < alerts.len() {
            "    },\n"
        } else {
            "    }\n"
        });
    }
    out.push_str("  ]\n");
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alerts::{AlertConfig, evaluate_alerts};
    use crate::telemetry::{MockProvider, TelemetryProvider};

    #[test]
    fn escapes_windows_paths_and_control_chars() {
        let escaped = escape_json("C:\\Users\\test\\a\"b\nc\t");
        assert_eq!(escaped, "C:\\\\Users\\\\test\\\\a\\\"b\\nc\\t");
    }

    #[test]
    fn emits_structured_json_with_expected_keys() {
        let mut mock = MockProvider::default();
        let snap = mock.collect().expect("mock");
        let alerts = evaluate_alerts(&snap, &AlertConfig::default());
        let json = snapshot_to_json(&snap, &alerts);
        assert!(json.starts_with('{') && json.ends_with('}'));
        assert!(json.contains("\"gpus\""));
        assert!(json.contains("\"processes\""));
        assert!(json.contains("\"alerts\""));
        assert!(json.contains("\"llm_headroom_hint\""));
    }
}
