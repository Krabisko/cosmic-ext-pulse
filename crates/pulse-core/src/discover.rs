//! LAN scan: TCP connect on well-known ports, then names from reverse DNS, page title, login realm or Server header.
use crate::http::Http;
use crate::model::MachineKind;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;

pub const PORTS: [u16; 6] = [22, 80, 443, 8006, 8123, 8096];

/// A host on the LAN that answered on at least one well-known port.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Found { pub ip: String, pub ports: Vec<u16>, pub hostname: Option<String>, pub title: Option<String> }

impl Found {
    pub fn name(&self) -> String {
        self.hostname.as_deref().and_then(|h| h.split('.').next()).filter(|h| !h.is_empty()).map(str::to_string)
            .or_else(|| self.title.as_deref().map(|t| t.chars().take(30).collect()))
            .unwrap_or_else(|| self.ip.clone())
    }
    pub fn kind(&self) -> MachineKind {
        guess(&self.ports, Some(&[self.hostname.as_deref(), self.title.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ")))
    }
}

/// Port first (8006 is Proxmox only), then the name; anything else is Other.
pub fn guess(ports: &[u16], name: Option<&str>) -> MachineKind {
    let h = name.unwrap_or("").to_lowercase();
    if ports.contains(&8006) || h.contains("proxmox") { MachineKind::Proxmox }
    else if ports.contains(&8123) || h.contains("home assistant") { MachineKind::HomeAssistant }
    else if ports.contains(&8096) || h.contains("jellyfin") || h.contains("plex") { MachineKind::Media }
    else if h.contains("pi-hole") || h.contains("adguard") { MachineKind::Dns }
    else if h.contains("truenas") || h.contains("unraid") || h.starts_with("nas") { MachineKind::Truenas }
    else if h.contains("opnsense") || h.contains("router") { MachineKind::Opnsense }
    else if h.split(['-', '.', ' ']).any(|p| p == "pi") || h.contains("raspberry") { MachineKind::RaspberryPi }
    else { MachineKind::Other }
}

/// Host addresses of the subnet without the address itself; anything bigger than a /24 is cut to the /24 around it.
pub fn candidates(ip: Ipv4Addr, prefix: u8) -> Vec<String> {
    let addr = u32::from(ip);
    let p = prefix.clamp(24, 30) as u32;
    let mask = u32::MAX << (32 - p);
    let net = addr & mask;
    let last = net | !mask;
    ((net + 1)..last).filter(|a| *a != addr).map(|a| Ipv4Addr::from(a).to_string()).collect()
}

/// First global IPv4 address and prefix from `ip -4 -o addr show scope global`, skipping tunnels, bridges and containers.
pub fn parse_local_address(out: &str) -> Option<(Ipv4Addr, u8)> {
    out.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let ifname = it.nth(1)?.trim_end_matches(':');
        if ["docker", "br-", "veth", "tun", "tap", "wg", "virbr", "lo", "tailscale", "zt"].iter().any(|p| ifname.starts_with(p)) { return None; }
        let cidr = it.skip_while(|w| *w != "inet").nth(1)?;
        let (a, p) = cidr.split_once('/')?;
        Some((a.parse().ok()?, p.parse().ok()?))
    })
}

pub async fn local_address() -> Option<(Ipv4Addr, u8)> {
    let out = tokio::process::Command::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]).output().await.ok()?;
    parse_local_address(&String::from_utf8_lossy(&out.stdout))
}

const GENERIC: [&str; 7] = ["login", "index", "welcome", "home", "sign in", "untitled", "document"];

/// A label for a web page: its title, else the login realm, else the Server header. Generic titles are skipped.
pub fn label(body: &str, www_authenticate: Option<&str>, server: Option<&str>) -> Option<String> {
    let lower = body.to_lowercase();
    let title = lower.find("<title").and_then(|i| {
        let start = lower[i..].find('>')? + i + 1;
        let end = lower[start..].find("</title>")? + start;
        Some(body[start..end].split_whitespace().collect::<Vec<_>>().join(" "))
    }).filter(|t| !t.is_empty());
    if let Some(t) = &title && !GENERIC.contains(&t.to_lowercase().as_str()) { return Some(t.clone()); }
    if title.is_some() { return None; }
    www_authenticate.and_then(|w| { let i = w.to_lowercase().find("realm=\"")? + 7; Some(w[i..].split('"').next()?.to_string()) }).filter(|r| !r.is_empty())
        .or_else(|| server.filter(|s| !s.is_empty()).map(str::to_string))
}

/// TCP-connect scan: `concurrency` at a time, `timeout_ms` per connect. Hosts are returned in the order given.
pub async fn scan_hosts(hosts: Vec<String>, ports: &[u16], concurrency: usize, timeout_ms: u64) -> Vec<Found> {
    let gate = Arc::new(Semaphore::new(concurrency));
    let mut tasks = Vec::new();
    for h in &hosts {
        for &p in ports {
            let (gate, h) = (gate.clone(), h.clone());
            tasks.push(tokio::spawn(async move {
                let _g = gate.acquire().await.ok()?;
                timeout(Duration::from_millis(timeout_ms), TcpStream::connect((h.as_str(), p))).await.ok()?.ok().map(|_| (h, p))
            }));
        }
    }
    let mut by_host: std::collections::HashMap<String, Vec<u16>> = Default::default();
    for t in tasks { if let Ok(Some((h, p))) = t.await { by_host.entry(h).or_default().push(p); } }
    hosts.into_iter().filter_map(|h| by_host.remove(&h).map(|mut ports| { ports.sort_unstable(); Found { ip: h, ports, hostname: None, title: None } })).collect()
}

async fn reverse(ip: &str) -> Option<String> {
    let addr: IpAddr = ip.parse().ok()?;
    let name = timeout(Duration::from_secs(2), tokio::task::spawn_blocking(move || dns_lookup::lookup_addr(&addr))).await.ok()?.ok()?.ok()?;
    (name != ip).then_some(name)
}

async fn page_label(http: &Http, ip: &str, ports: &[u16]) -> Option<String> {
    for (port, tls) in [(443u16, true), (8006, true), (80, false), (8123, false), (8096, false)] {
        if !ports.contains(&port) { continue; }
        let url = format!("{}://{ip}:{port}/", if tls { "https" } else { "http" });
        if let Ok(p) = http.probe(&url).await && let Some(l) = label(&p.body, p.www_authenticate.as_deref(), p.server.as_deref()) { return Some(l); }
    }
    None
}

/// Scans the LAN this machine is on. `names` (IP to name, e.g. from the router's ARP table) fills in hosts without reverse DNS.
/// None when no usable local address was found.
pub async fn scan_lan(http: &Http, names: &std::collections::HashMap<String, String>) -> Option<Vec<Found>> {
    let (ip, prefix) = local_address().await?;
    let mut found = scan_hosts(candidates(ip, prefix), &PORTS, 100, 600).await;
    let enrich = found.iter().map(|f| async { (reverse(&f.ip).await, timeout(Duration::from_secs(3), page_label(http, &f.ip, &f.ports)).await.ok().flatten()) });
    let enriched = futures_util::future::join_all(enrich).await;
    for (f, (host, title)) in found.iter_mut().zip(enriched) {
        f.hostname = host.or_else(|| names.get(&f.ip).cloned());
        f.title = title;
    }
    found.sort_by_key(|f| f.ip.rsplit('.').next().and_then(|n| n.parse::<u8>().ok()).unwrap_or(0));
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MachineKind;

    #[test]
    fn candidates_cover_the_subnet_without_network_broadcast_or_self() {
        let c = candidates(Ipv4Addr::new(192, 168, 1, 50), 24);
        assert_eq!(c.len(), 253);
        assert!(!c.contains(&"192.168.1.50".to_string()) && !c.contains(&"192.168.1.0".to_string()) && !c.contains(&"192.168.1.255".to_string()));
        assert_eq!(c[0], "192.168.1.1");
    }

    #[test]
    fn a_bigger_subnet_is_cut_to_the_24_around_the_address_and_small_ones_shrink() {
        assert_eq!(candidates(Ipv4Addr::new(10, 0, 5, 9), 16).len(), 253);
        assert_eq!(candidates(Ipv4Addr::new(10, 0, 5, 9), 30).len(), 1);
        assert!(candidates(Ipv4Addr::new(10, 0, 5, 9), 30).iter().all(|a| a.starts_with("10.0.5.")));
    }

    #[test]
    fn guess_goes_by_port_first_then_by_name() {
        assert_eq!(guess(&[22, 8006], None), MachineKind::Proxmox);
        assert_eq!(guess(&[80], Some("Pi-hole admin")), MachineKind::Dns);
        assert_eq!(guess(&[443], Some("TrueNAS - login")), MachineKind::Truenas);
        assert_eq!(guess(&[443], Some("OPNsense")), MachineKind::Opnsense);
        assert_eq!(guess(&[22], Some("pi-garage")), MachineKind::RaspberryPi);
        assert_eq!(guess(&[8123], None), MachineKind::HomeAssistant);
        assert_eq!(guess(&[8096], None), MachineKind::Media);
        assert_eq!(guess(&[22], None), MachineKind::Other);
    }

    #[test]
    fn found_name_prefers_hostname_then_title_then_ip() {
        let f = |h: Option<&str>, t: Option<&str>| Found { ip: "10.0.0.9".into(), ports: vec![80], hostname: h.map(Into::into), title: t.map(Into::into) };
        assert_eq!(f(Some("atlas.lan"), Some("x")).name(), "atlas");
        assert_eq!(f(None, Some("Proxmox Virtual Environment and a very long title indeed")).name(), "Proxmox Virtual Environment an");
        assert_eq!(f(None, None).name(), "10.0.0.9");
    }

    #[test]
    fn label_is_page_title_else_realm_else_server_header_and_skips_generic_titles() {
        assert_eq!(label("<html><title> Pi-hole  Admin </title>", None, None).as_deref(), Some("Pi-hole Admin"));
        assert_eq!(label("", Some("Basic realm=\"OPNsense\""), Some("nginx")).as_deref(), Some("OPNsense"));
        assert_eq!(label("", None, Some("lighttpd")).as_deref(), Some("lighttpd"));
        assert_eq!(label("<title>Login</title>", None, None), None);
        assert_eq!(label("", None, None), None);
    }

    #[tokio::test]
    async fn scan_finds_hosts_with_open_ports_and_ignores_closed_ones() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let found = scan_hosts(vec!["127.0.0.1".into(), "192.0.2.77".into()], &[port, 1], 50, 400).await;
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].ip.as_str(), found[0].ports.clone()), ("127.0.0.1", vec![port]));
    }

    #[test]
    fn ip_output_is_parsed_and_virtual_interfaces_are_skipped() {
        let out = "2: eno1    inet 192.168.1.50/24 brd 192.168.1.255 scope global dynamic eno1\n3: docker0    inet 172.17.0.1/16 scope global docker0\n4: wg0    inet 10.8.0.2/24 scope global wg0\n";
        assert_eq!(parse_local_address(out), Some((Ipv4Addr::new(192, 168, 1, 50), 24)));
        assert_eq!(parse_local_address("4: wg0    inet 10.8.0.2/24 scope global wg0\n"), None);
    }
}
