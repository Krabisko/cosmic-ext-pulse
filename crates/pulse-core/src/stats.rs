//! Parser for the `pulse-stats` forced command output.
use std::collections::HashMap;

/// One sample. Rates are bytes per second.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stats {
    pub cpu_pct: f64,
    pub mem_used_kb: u64,
    pub mem_total_kb: u64,
    pub temp_c: Option<i32>,
    pub rx_bps: u64,
    pub tx_bps: u64,
    /// Line 2 of the script: hardware summary. None from older scripts.
    pub specs: Option<String>,
}

/// Parses `cpu=12.3 mem_used=.. mem_total=.. [temp=54] rx=.. tx=..` (any order, unknown keys ignored). None when a required field is missing or invalid.
pub fn parse_stats(text: &str) -> Option<Stats> {
    let text = text.trim();
    let mut lines = text.lines();
    let kv: HashMap<&str, &str> = lines.next()?.split_whitespace().filter_map(|p| p.split_once('=')).collect();
    let mem_total_kb: u64 = kv.get("mem_total")?.parse().ok().filter(|&t| t > 0)?;
    Some(Stats {
        cpu_pct: kv.get("cpu")?.parse::<f64>().ok().filter(|v| v.is_finite())?.clamp(0.0, 100.0),
        mem_used_kb: kv.get("mem_used")?.parse().ok()?,
        mem_total_kb,
        temp_c: kv.get("temp").and_then(|t| t.parse().ok()),
        rx_bps: kv.get("rx")?.parse().ok()?,
        tx_bps: kv.get("tx")?.parse().ok()?,
        specs: lines.next().and_then(|l| l.strip_prefix("specs=")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
    })
}

fn gb(kb: u64) -> String {
    let g = kb as f64 / 1024.0 / 1024.0;
    if g < 10.0 { format!("{g:.1}") } else { format!("{}", g.round() as u64) }
}

pub fn rate(bps: u64) -> String {
    if bps >= 1_000_000 {
        format!("{:.1} MB/s", bps as f64 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{} kB/s", (bps as f64 / 1000.0).round() as u64)
    } else {
        format!("{bps} B/s")
    }
}

impl Stats {
    /// `CPU 12% · RAM 9.1/62 GB · 54 °C · ↓1.2 MB/s · ↑80 kB/s`
    pub fn line(&self) -> String {
        let mut parts = vec![format!("CPU {}%", self.cpu_pct.round() as u32), format!("RAM {}/{} GB", gb(self.mem_used_kb), gb(self.mem_total_kb))];
        if let Some(t) = self.temp_c { parts.push(format!("{t} °C")); }
        parts.push(format!("↓{}", rate(self.rx_bps)));
        parts.push(format!("↑{}", rate(self.tx_bps)));
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_pulse_stats_output() {
        let s = parse_stats("cpu=12.3 mem_used=9500000 mem_total=65000000 temp=54 rx=1200000 tx=80000\nspecs=Ryzen 7 · 16 threads · 2 TB disk\n").unwrap();
        assert_eq!((s.cpu_pct, s.mem_used_kb, s.mem_total_kb, s.temp_c, s.rx_bps, s.tx_bps), (12.3, 9_500_000, 65_000_000, Some(54), 1_200_000, 80_000));
        assert_eq!(s.specs.as_deref(), Some("Ryzen 7 · 16 threads · 2 TB disk"));
    }

    #[test]
    fn temp_is_optional_and_field_order_does_not_matter() {
        let s = parse_stats("rx=1 tx=2 mem_total=10 mem_used=5 cpu=150").unwrap();
        assert_eq!((s.temp_c, s.cpu_pct, s.specs), (None, 100.0, None));
    }

    #[test]
    fn garbage_and_missing_required_fields_give_none() {
        assert!(parse_stats("").is_none());
        assert!(parse_stats("Welcome to Debian!").is_none());
        assert!(parse_stats("cpu=1 mem_used=1 mem_total=0 rx=0 tx=0").is_none());
    }

    #[test]
    fn line_formats_like_the_phone() {
        let s = parse_stats("cpu=12.3 mem_used=9500000 mem_total=65000000 temp=54 rx=1200000 tx=80000").unwrap();
        assert_eq!(s.line(), "CPU 12% · RAM 9.1/62 GB · 54 °C · ↓1.2 MB/s · ↑80 kB/s".replace(" · ↑", " · ↑"));
    }
}
