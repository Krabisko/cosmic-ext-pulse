//! Numbers for the dashboard's metric tiles, computed from machine statuses. Pure, so they are tested without a window.
use pulse_core::ipc::MachineStatus;
use serde::{Deserialize, Serialize};

pub const ALL: [&str; 6] = ["cpu", "mem", "hottest", "response", "down", "up"];

pub fn title(id: &str) -> &'static str {
    match id { "cpu" => "CPU", "mem" => "Memory", "hottest" => "Hottest", "response" => "Response", "down" => "Download", "up" => "Upload", _ => "?" }
}

/// Which metric tiles show, in what order. Stored as JSON in the `ui.metrics` setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout { pub order: Vec<String>, pub hidden: Vec<String> }

impl Default for Layout {
    fn default() -> Self { Layout { order: ALL.iter().map(|s| s.to_string()).collect(), hidden: vec![] } }
}

impl Layout {
    /// Reads the stored JSON, dropping unknown tiles and adding any that are missing (so new tiles appear after an update).
    pub fn parse(json: &str) -> Layout {
        let mut l: Layout = serde_json::from_str(json).unwrap_or_default();
        l.order.retain(|m| ALL.contains(&m.as_str()));
        l.order.dedup();
        l.hidden.retain(|m| ALL.contains(&m.as_str()));
        for m in ALL { if !l.order.iter().any(|o| o == m) { l.order.push(m.to_string()); } }
        l
    }
    pub fn to_json(&self) -> String { serde_json::to_string(self).unwrap_or_default() }
    pub fn visible(&self) -> Vec<&str> { self.order.iter().filter(|m| !self.hidden.contains(m)).map(String::as_str).collect() }
    /// Moves a tile one place left (`dir` -1) or right (+1) among all tiles. Hidden ones keep their slot.
    pub fn shift(&mut self, id: &str, dir: i32) {
        if let Some(i) = self.order.iter().position(|m| m == id) {
            let j = i as i32 + dir;
            if (0..self.order.len() as i32).contains(&j) { self.order.swap(i, j as usize); }
        }
    }
    pub fn hide(&mut self, id: &str) { if !self.hidden.iter().any(|m| m == id) { self.hidden.push(id.into()); } }
    pub fn show(&mut self, id: &str) { self.hidden.retain(|m| m != id); }
}

/// The hottest machine: `(name, °C)`.
pub fn hottest(s: &[&MachineStatus]) -> Option<(String, i32)> {
    s.iter().filter_map(|x| x.stats.as_ref().and_then(|st| st.temp_c).map(|t| (x.name.clone(), t))).max_by_key(|(_, t)| *t)
}

/// Mean response time of machines that are up, in ms.
pub fn avg_response(s: &[&MachineStatus]) -> Option<f64> {
    let v: Vec<u64> = s.iter().filter(|x| x.up).filter_map(|x| x.latency_ms).collect();
    (!v.is_empty()).then(|| v.iter().sum::<u64>() as f64 / v.len() as f64)
}

/// Sum of download and upload rates, bytes per second.
pub fn traffic(s: &[&MachineStatus]) -> (u64, u64) {
    s.iter().filter_map(|x| x.stats.as_ref()).fold((0, 0), |(r, t), st| (r + st.rx_bps, t + st.tx_bps))
}

/// Average CPU % over machines that report it.
pub fn avg_cpu(s: &[&MachineStatus]) -> Option<f64> {
    let v: Vec<f64> = s.iter().filter_map(|x| x.stats.as_ref().map(|st| st.cpu_pct)).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// `(used_kb, total_kb)` per machine that reports memory, with its index in `s`.
pub fn memory_slices(s: &[&MachineStatus]) -> Vec<(usize, u64, u64)> {
    s.iter().enumerate().filter_map(|(i, x)| x.stats.as_ref().map(|st| (i, st.mem_used_kb, st.mem_total_kb))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_core::stats::Stats;

    fn st(id: i64, name: &str, up: bool, lat: u64, cpu: f64, temp: Option<i32>, used: u64, total: u64, rx: u64, tx: u64) -> MachineStatus {
        MachineStatus { id, name: name.into(), up, latency_ms: up.then_some(lat), method: None, via_away: false, checked_at: 0, error: None, service: None,
            stats: up.then_some(Stats { cpu_pct: cpu, mem_used_kb: used, mem_total_kb: total, temp_c: temp, rx_bps: rx, tx_bps: tx, specs: None }) }
    }

    fn sample() -> Vec<MachineStatus> {
        vec![st(1, "a", true, 2, 10.0, Some(50), 8, 32, 100, 10), st(2, "b", true, 4, 30.0, Some(61), 4, 16, 200, 20), st(3, "c", false, 0, 0.0, None, 0, 0, 0, 0)]
    }

    #[test]
    fn hottest_response_cpu_and_traffic_ignore_machines_that_are_down() {
        let v = sample();
        let s: Vec<&MachineStatus> = v.iter().collect();
        assert_eq!(hottest(&s), Some(("b".into(), 61)));
        assert_eq!(avg_response(&s), Some(3.0));
        assert_eq!(avg_cpu(&s), Some(20.0));
        assert_eq!(traffic(&s), (300, 30));
        assert_eq!(memory_slices(&s), vec![(0, 8, 32), (1, 4, 16)]);
    }

    #[test]
    fn nothing_up_gives_no_numbers_not_zeroes() {
        let v = vec![st(1, "a", false, 0, 0.0, None, 0, 0, 0, 0)];
        let s: Vec<&MachineStatus> = v.iter().collect();
        assert_eq!((hottest(&s), avg_response(&s), avg_cpu(&s)), (None, None, None));
        assert_eq!(traffic(&s), (0, 0));
    }

    #[test]
    fn layout_defaults_all_tiles_and_repairs_stored_json() {
        assert_eq!(Layout::default().visible().len(), 6);
        let l = Layout::parse(r#"{"order":["mem","bogus","cpu"],"hidden":["cpu","nope"]}"#);
        assert_eq!(l.order, vec!["mem", "cpu", "hottest", "response", "down", "up"]);
        assert_eq!(l.hidden, vec!["cpu"]);
        assert_eq!(Layout::parse("not json"), Layout::default());
    }

    #[test]
    fn tiles_move_hide_and_come_back() {
        let mut l = Layout::default();
        l.shift("mem", -1);
        assert_eq!(&l.order[..2], ["mem", "cpu"]);
        l.shift("mem", -1);
        assert_eq!(l.order[0], "mem", "cannot move past the start");
        l.hide("cpu");
        assert!(!l.visible().contains(&"cpu"));
        l.show("cpu");
        assert!(l.visible().contains(&"cpu"));
    }
}
