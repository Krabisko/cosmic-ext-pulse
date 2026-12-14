//! Service connectors: one status line per service, read with a read-only token. Pure parsing lives here; network code is in `http`/`services`.
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector { Pihole, Jellyfin, Plex, HomeAssistant, Sonarr, Radarr, Nut, Proxmox, Opnsense, Truenas }

impl Connector {
    pub const ALL: [Connector; 10] = [Self::Pihole, Self::Jellyfin, Self::Plex, Self::HomeAssistant, Self::Sonarr, Self::Radarr, Self::Nut, Self::Proxmox, Self::Opnsense, Self::Truenas];

    /// Name stored in the database and in backups (the phone's constants).
    pub fn name(self) -> &'static str {
        match self {
            Self::Pihole => "PIHOLE", Self::Jellyfin => "JELLYFIN", Self::Plex => "PLEX", Self::HomeAssistant => "HOME_ASSISTANT",
            Self::Sonarr => "SONARR", Self::Radarr => "RADARR", Self::Nut => "NUT", Self::Proxmox => "PROXMOX", Self::Opnsense => "OPNSENSE", Self::Truenas => "TRUENAS",
        }
    }
    pub fn from_name(n: &str) -> Option<Self> { Self::ALL.into_iter().find(|c| c.name() == n) }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pihole => "Pi-hole", Self::Jellyfin => "Jellyfin", Self::Plex => "Plex", Self::HomeAssistant => "Home Assistant",
            Self::Sonarr => "Sonarr", Self::Radarr => "Radarr", Self::Nut => "UPS (NUT)", Self::Proxmox => "Proxmox", Self::Opnsense => "OPNsense", Self::Truenas => "TrueNAS",
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Self::Pihole => 80, Self::Jellyfin => 8096, Self::Plex => 32400, Self::HomeAssistant => 8123, Self::Sonarr => 8989,
            Self::Radarr => 7878, Self::Nut => 3493, Self::Proxmox => 8006, Self::Opnsense | Self::Truenas => 443,
        }
    }
    pub fn https(self) -> bool { matches!(self, Self::Proxmox | Self::Opnsense | Self::Truenas) }
    pub fn needs_token(self) -> bool { self != Self::Nut }
    pub fn token_hint(self) -> &'static str {
        match self {
            Self::Pihole => "Password or app password (v6) or API token (v5)",
            Self::Jellyfin => "API key (Dashboard → API Keys)",
            Self::Plex => "X-Plex-Token",
            Self::HomeAssistant => "Long-lived access token",
            Self::Sonarr | Self::Radarr => "API key (Settings → General)",
            Self::Nut => "",
            Self::Proxmox => "Write it as user@realm!token-name=secret. Give the user and the token the PVEAuditor role (PVEVMUser too for the power buttons).",
            Self::Opnsense => "Write it as key:secret: the two values from the downloaded key file joined by a colon. Leave out the key= and secret= labels.",
            Self::Truenas => "Paste the whole API key. It starts with the key's own number and a dash (1-…). Use a user with the Readonly Admin role.",
        }
    }

    /// Why `token` cannot be right for this service, or None when it looks fine or is empty. Checks the shape only.
    pub fn token_problem(self, token: &str) -> Option<&'static str> {
        let t = token.trim();
        if t.is_empty() { return None; }
        match self {
            Self::Proxmox => {
                let ok = t.split_once('!').is_some_and(|(user, rest)| {
                    user.split_once('@').is_some_and(|(u, r)| !u.is_empty() && !r.is_empty() && !user.contains(['=', ' ']))
                        && rest.split_once('=').is_some_and(|(n, s)| !n.is_empty() && !s.is_empty() && !n.contains(char::is_whitespace) && !s.contains(char::is_whitespace))
                });
                (!ok).then_some("Use user@realm!token-name=secret, for example pulse@pve!phone=<secret>")
            }
            Self::Opnsense => {
                if t.to_lowercase().starts_with("key=") || t.contains("secret=") { Some("Leave out the key= and secret= labels: use <key>:<secret>") }
                else if t.matches(':').count() != 1 || t.starts_with(':') || t.ends_with(':') { Some("Use <key>:<secret>, the two values joined by one colon") }
                else { None }
            }
            Self::Truenas => {
                let ok = t.split_once('-').is_some_and(|(n, rest)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !rest.is_empty() && !rest.contains(char::is_whitespace));
                (!ok).then_some("It starts with a number and a dash, like 1-…")
            }
            _ => None,
        }
    }
}

/// Service base URL: the machine's field, or `scheme://host:default-port`.
pub fn base_url(c: Connector, host: &str, connector_url: &str) -> String {
    let u = connector_url.trim().trim_end_matches('/');
    if u.is_empty() { format!("{}://{host}:{}", if c.https() { "https" } else { "http" }, c.default_port()) } else { u.to_string() }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum ConnError {
    #[error("HTTP {0}")]
    Http(u16),
    #[error("unexpected reply")]
    Parse,
    #[error("{0}")]
    Network(String),
}

fn json(text: &str) -> Result<Value, ConnError> { serde_json::from_str(text).map_err(|_| ConnError::Parse) }
fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(Value::as_str) }

/// "OPNsense: 1/2 gateways online"
pub fn opnsense_line(text: &str) -> Result<String, ConnError> {
    let v = json(text)?;
    let gw = v.get("items").and_then(Value::as_array).ok_or(ConnError::Parse)?;
    let up = gw.iter().filter(|g| s(g, "status_translated").is_some_and(|t| t.eq_ignore_ascii_case("online")) || s(g, "status") == Some("none")).count();
    Ok(format!("OPNsense: {up}/{} gateways online", gw.len()))
}

/// "TrueNAS: NAS online, tank degraded · 2 alerts"
pub fn truenas_line(pools: &str, alerts: &str) -> Result<String, ConnError> {
    let p = json(pools)?;
    let names: Vec<String> = p.as_array().ok_or(ConnError::Parse)?.iter().map(|o| format!("{} {}", s(o, "name").unwrap_or("?"), s(o, "status").unwrap_or("?").to_lowercase())).collect();
    let n = json(alerts)?.as_array().ok_or(ConnError::Parse)?.iter().filter(|a| a.get("dismissed").and_then(Value::as_bool) != Some(true)).count();
    let mut line = format!("TrueNAS: {}", if names.is_empty() { "no pools".to_string() } else { names.join(", ") });
    if n > 0 { line += &format!(" · {n} alert{}", if n > 1 { "s" } else { "" }); }
    Ok(line)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Guest { pub vmid: u32, pub name: String, pub node: String, pub kind: String, pub running: bool }

/// Every VM and container on the cluster (templates left out), sorted by id.
pub fn parse_guests(text: &str) -> Result<Vec<Guest>, ConnError> {
    let v = json(text)?;
    let mut g: Vec<Guest> = v.get("data").and_then(Value::as_array).ok_or(ConnError::Parse)?.iter()
        .filter(|o| o.get("template").and_then(Value::as_i64) != Some(1))
        .filter_map(|o| {
            let kind = s(o, "type")?;
            (kind == "qemu" || kind == "lxc").then(|| Some(Guest {
                vmid: o.get("vmid")?.as_u64()? as u32, name: s(o, "name").unwrap_or("?").into(), node: s(o, "node")?.into(),
                kind: kind.into(), running: s(o, "status") == Some("running"),
            })).flatten()
        }).collect();
    g.sort_by_key(|g| g.vmid);
    Ok(g)
}

pub fn proxmox_line(g: &[Guest]) -> String { format!("Proxmox: {}/{} guests running", g.iter().filter(|g| g.running).count(), g.len()) }

/// Relative API path for a power action. Only start, shutdown, reboot and stop on qemu or lxc, on a plain node name.
pub fn power_path(node: &str, kind: &str, vmid: u32, op: &str) -> Result<String, ConnError> {
    let ok_node = !node.is_empty() && node.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !ok_node || !matches!(kind, "qemu" | "lxc") || !matches!(op, "start" | "shutdown" | "reboot" | "stop") { return Err(ConnError::Parse); }
    Ok(format!("/api2/json/nodes/{node}/{kind}/{vmid}/status/{op}"))
}

/// IP to name from an ARP table reply. The host name wins over the maker's name.
pub fn parse_arp(text: &str) -> Result<HashMap<String, String>, ConnError> {
    let v = json(text)?;
    let rows = v.as_array().or_else(|| v.get("rows").and_then(Value::as_array)).ok_or(ConnError::Parse)?;
    Ok(rows.iter().filter_map(|r| {
        let ip = s(r, "ip")?;
        let name = s(r, "hostname").filter(|h| !h.is_empty() && *h != "?").or_else(|| s(r, "manufacturer").filter(|m| !m.is_empty()))?;
        Some((ip.to_string(), name.to_string()))
    }).collect())
}

/// NUT address: "host", "host:port" or a URL; a blank field falls back to the machine's own host.
pub fn nut_target(base: &str, own_host: &str, default_port: u16) -> (String, u16) {
    let t = base.trim().trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
    let (h, p) = match t.rsplit_once(':') { Some((h, p)) => (h, p.parse().ok()), None => (t, None) };
    (if h.is_empty() { own_host.to_string() } else { h.to_string() }, p.unwrap_or(default_port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_names_match_phone_constants_and_defaults() {
        assert_eq!(Connector::from_name("HOME_ASSISTANT"), Some(Connector::HomeAssistant));
        assert_eq!(Connector::from_name("nope"), None);
        assert_eq!((Connector::Proxmox.default_port(), Connector::Proxmox.https()), (8006, true));
        assert!(!Connector::Nut.needs_token());
        assert_eq!(Connector::Opnsense.name(), "OPNSENSE");
    }

    #[test]
    fn token_shapes_are_checked_like_the_phone() {
        assert_eq!(Connector::Proxmox.token_problem("pulse@pve!phone=abc-123"), None);
        assert!(Connector::Proxmox.token_problem("abc").is_some());
        assert!(Connector::Proxmox.token_problem("pulse@pve!phone").is_some());
        assert_eq!(Connector::Opnsense.token_problem("key:secret"), None);
        assert!(Connector::Opnsense.token_problem("key=abc:secret=def").is_some());
        assert!(Connector::Opnsense.token_problem("a:b:c").is_some());
        assert!(Connector::Opnsense.token_problem(":x").is_some());
        assert_eq!(Connector::Truenas.token_problem("1-abcDEF"), None);
        assert!(Connector::Truenas.token_problem("abcdef").is_some());
        assert_eq!(Connector::Jellyfin.token_problem("anything"), None);
        assert_eq!(Connector::Proxmox.token_problem("   "), None);
    }

    #[test]
    fn base_url_uses_the_field_or_scheme_host_default_port() {
        assert_eq!(base_url(Connector::Proxmox, "10.0.0.2", ""), "https://10.0.0.2:8006");
        assert_eq!(base_url(Connector::Jellyfin, "10.0.0.4", " http://jf.lan:8096/ "), "http://jf.lan:8096");
    }

    #[test]
    fn opnsense_line_counts_online_gateways() {
        let t = r#"{"items":[{"name":"WAN","status_translated":"Online","status":"none"},{"name":"WAN2","status_translated":"Offline","status":"down"}]}"#;
        assert_eq!(opnsense_line(t).unwrap(), "OPNsense: 1/2 gateways online");
        assert!(opnsense_line("<html>").is_err());
    }

    #[test]
    fn truenas_line_lists_pools_and_counts_undismissed_alerts() {
        let pools = r#"[{"name":"NAS","status":"ONLINE"},{"name":"tank","status":"DEGRADED"}]"#;
        let alerts = r#"[{"dismissed":false},{"dismissed":true},{"dismissed":false}]"#;
        assert_eq!(truenas_line(pools, alerts).unwrap(), "TrueNAS: NAS online, tank degraded · 2 alerts");
        assert_eq!(truenas_line("[]", "[]").unwrap(), "TrueNAS: no pools");
    }

    #[test]
    fn proxmox_guests_skip_templates_and_unknown_kinds_sorted_by_vmid() {
        let t = r#"{"data":[{"vmid":200,"name":"truenas","node":"pve","type":"qemu","status":"running"},
            {"vmid":100,"name":"opnsense","node":"pve","type":"qemu","status":"stopped"},
            {"vmid":9000,"name":"tpl","node":"pve","type":"qemu","template":1},
            {"vmid":5,"node":"pve","type":"storage"}]}"#;
        let g = parse_guests(t).unwrap();
        assert_eq!(g.iter().map(|g| (g.vmid, g.running)).collect::<Vec<_>>(), vec![(100, false), (200, true)]);
        assert_eq!(proxmox_line(&g), "Proxmox: 1/2 guests running");
    }

    #[test]
    fn arp_names_prefer_hostname_over_maker() {
        let t = r#"{"rows":[{"ip":"192.168.1.5","hostname":"printer","manufacturer":"HP"},{"ip":"192.168.1.6","hostname":"?","manufacturer":"Apple"},{"ip":"192.168.1.7","hostname":"","manufacturer":""}]}"#;
        let m = parse_arp(t).unwrap();
        assert_eq!((m["192.168.1.5"].as_str(), m["192.168.1.6"].as_str(), m.get("192.168.1.7")), ("printer", "Apple", None));
    }

    #[test]
    fn nut_target_falls_back_to_the_machine_host() {
        assert_eq!(nut_target("", "10.0.0.9", 3493), ("10.0.0.9".into(), 3493));
        assert_eq!(nut_target("ups.lan:3494", "x", 3493), ("ups.lan".into(), 3494));
        assert_eq!(nut_target("http://ups.lan/", "x", 3493), ("ups.lan".into(), 3493));
    }

    #[test]
    fn proxmox_power_ops_and_node_names_are_validated() {
        assert!(power_path("pve", "qemu", 100, "start").is_ok());
        assert!(power_path("pve", "lxc", 5, "stop").is_ok());
        assert!(power_path("pve", "qemu", 100, "destroy").is_err());
        assert!(power_path("pve/../x", "qemu", 100, "start").is_err());
        assert!(power_path("pve", "disk", 100, "start").is_err());
    }
}
