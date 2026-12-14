//! `PULSE_DEMO=1 pulsed`: an in-memory homelab with moving numbers and no network access, for screenshots and trying the UI.
use pulse_core::api::Api;
use pulse_core::ipc::MachineStatus;
use pulse_core::model::{Machine, MachineKind};
use pulse_core::stats::Stats;

fn m(name: &str, kind: MachineKind, host: &str, f: impl FnOnce(&mut Machine)) -> Machine {
    let mut m = Machine { name: name.into(), host: host.into(), kind, check_port: kind.default_port(), ..Machine::default() };
    f(&mut m);
    m
}

pub fn seed(api: &Api) {
    let rows = [
        m("Atlas", MachineKind::Desktop, "192.168.1.50", |m| { m.mac = "02:00:5E:10:20:8F".into(); m.ssh_user = "pulsesleep".into(); m.alert = true; m.actions = true; }),
        m("Laptop", MachineKind::Laptop, "192.168.1.60", |m| { m.mac = "AA:BB:CC:DD:EE:01".into(); m.ssh_user = "pulsesleep".into(); }),
        m("Proxmox", MachineKind::Proxmox, "192.168.1.2", |m| { m.connector = "PROXMOX".into(); m.ssh_user = "pulsewake".into(); m.alert = true; }),
        m("TrueNAS", MachineKind::Truenas, "192.168.1.3", |m| { m.connector = "TRUENAS".into(); m.alert = true; }),
        m("OPNsense", MachineKind::Opnsense, "192.168.1.1", |m| { m.connector = "OPNSENSE".into(); m.alert = true; }),
        m("Pi-hole", MachineKind::Dns, "192.168.1.4", |m| { m.connector = "PIHOLE".into(); }),
        m("Home Assistant", MachineKind::HomeAssistant, "192.168.1.5", |m| { m.connector = "HOME_ASSISTANT".into(); }),
        m("Jellyfin", MachineKind::Media, "192.168.1.6", |m| { m.connector = "JELLYFIN".into(); }),
        m("Minecraft", MachineKind::Container, "192.168.1.7", |_| {}),
    ];
    for r in rows { let _ = api.put_machine(r); }
    // PULSE_DEMO_SSH_PORT=NNNN adds a machine that points at a local test sshd, to try the terminal and files tabs.
    if let Some(port) = std::env::var("PULSE_DEMO_SSH_PORT").ok().and_then(|p| p.parse().ok()) {
        let _ = api.put_machine(m("Sandbox", MachineKind::RaspberryPi, "127.0.0.1", |m| { m.ssh_port = port; m.check_port = port; m.term_user = std::env::var("USER").unwrap_or_default().to_lowercase(); }));
    }
}

fn wave(t: f32, period: f32, lo: f32, hi: f32, phase: f32) -> f32 {
    lo + (hi - lo) * (0.5 + 0.5 * ((t / period) * std::f32::consts::TAU + phase).sin())
}

/// Synthetic statuses for demo machines at time `t` seconds.
pub fn statuses(api: &Api, t: f32, now: i64) -> Vec<MachineStatus> {
    api.machines().unwrap_or_default().into_iter().enumerate().map(|(i, mc)| {
        let up = mc.name != "Laptop";
        let ph = i as f32 * 1.3;
        let stats = (up && (!mc.ssh_user.is_empty())).then(|| Stats {
            cpu_pct: wave(t, 23.0, 4.0, 55.0, ph) as f64,
            mem_used_kb: (wave(t, 90.0, 14.0, 22.0, ph) * 1024.0 * 1024.0) as u64,
            mem_total_kb: (if mc.name == "Atlas" { 62.0 } else { 32.0 } * 1024.0 * 1024.0) as u64,
            temp_c: Some(wave(t, 31.0, 38.0, 61.0, ph) as i32),
            rx_bps: (wave(t, 11.0, 2e4, 4e6, ph)) as u64,
            tx_bps: (wave(t, 17.0, 1e4, 6e5, ph)) as u64,
            specs: Some(match mc.name.as_str() { "Atlas" => "Ryzen 7 · 16 threads · 2 TB disk".into(), "Proxmox" => "Xeon E3 · 8 threads · 238 GB disk".into(), _ => "4 threads".into() }),
        });
        let service = up.then(|| match mc.connector.as_str() {
            "PROXMOX" => Some("Proxmox: 4/6 guests running".to_string()),
            "TRUENAS" => Some("TrueNAS: NAS online".into()),
            "OPNSENSE" => Some("OPNsense: 1/1 gateways online".into()),
            "PIHOLE" => Some(format!("Pi-hole: {} queries · 23% blocked", 1200 + (t as u32) % 50)),
            "HOME_ASSISTANT" => Some("212 entities · 3 unavailable".into()),
            "JELLYFIN" => Some("Jellyfin: idle".into()),
            _ => None,
        }).flatten();
        MachineStatus { id: mc.id, name: mc.name, up, latency_ms: up.then(|| 1 + (i as u64 * 3) % 9), method: up.then(|| "ping".into()), stats, service, via_away: false, checked_at: now, error: None }
    }).collect()
}
