//! Wake-on-LAN: MAC parsing, magic packet, route choice, direct broadcast.
use tokio::net::UdpSocket;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeMethod { Auto, Direct, ProxmoxSsh }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeRoute { Direct, Relay }

/// Parses `AA:BB:CC:DD:EE:FF`, `AA-BB-..` or `AABBCCDDEEFF`. Separators must not be mixed.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let t = text.trim();
    let hex: String = match t.len() {
        12 => t.to_string(),
        17 => {
            let sep = t.as_bytes()[2];
            if sep != b':' && sep != b'-' { return None; }
            if t.bytes().enumerate().any(|(i, b)| (i % 3 == 2) != (b == sep)) { return None; }
            t.chars().filter(|&c| c != sep as char).collect()
        }
        _ => return None,
    };
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let mut out = [0u8; 6];
    for (i, o) in out.iter_mut().enumerate() { *o = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?; }
    Some(out)
}

/// `AA:BB:CC:DD:EE:FF`
pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The only form the relay wrapper accepts: exactly 17 chars, colon separated hex pairs.
pub fn valid_mac(s: &str) -> bool {
    s.len() == 17 && s.bytes().enumerate().all(|(i, b)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() })
}

/// 6 x 0xFF then the MAC 16 times (102 bytes).
pub fn magic_packet(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xFF; 6];
    for _ in 0..16 { p.extend_from_slice(&mac); }
    p
}

/// Auto: broadcast directly on the home LAN, relay when away. No cross fallback: a UDP broadcast never reports failure.
pub fn routes(method: WakeMethod, on_lan: bool, relay_configured: bool) -> Vec<WakeRoute> {
    match method {
        WakeMethod::Direct => vec![WakeRoute::Direct],
        WakeMethod::ProxmoxSsh => vec![WakeRoute::Relay],
        WakeMethod::Auto if on_lan || !relay_configured => vec![WakeRoute::Direct],
        WakeMethod::Auto => vec![WakeRoute::Relay],
    }
}

/// Sends the magic packet three times to every address in `targets` (subnet broadcast, 255.255.255.255).
pub async fn send_direct(mac: [u8; 6], targets: &[String], port: u16) -> std::io::Result<()> {
    let payload = magic_packet(mac);
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    sock.set_broadcast(true)?;
    let mut seen = std::collections::HashSet::new();
    for t in targets.iter().filter(|t| seen.insert(t.as_str())) {
        for _ in 0..3 { sock.send_to(&payload, (t.as_str(), port)).await?; }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mac_accepts_colon_dash_and_bare_forms() {
        let want = [0x02, 0x00, 0x5E, 0x10, 0x20, 0x8F];
        assert_eq!(parse_mac("02:00:5E:10:20:8F"), Some(want));
        assert_eq!(parse_mac(" 02-00-5e-10-20-8f "), Some(want));
        assert_eq!(parse_mac("02005E10208F"), Some(want));
        assert_eq!(parse_mac("02:00:5E:10:20"), None);
        assert_eq!(parse_mac("02:00:5E:10:20:8F;rm -rf /"), None);
        assert_eq!(parse_mac("02:00-5E:10:20:8F"), None);
    }

    #[test]
    fn magic_packet_is_six_ff_then_mac_sixteen_times() {
        let p = magic_packet([1, 2, 3, 4, 5, 6]);
        assert_eq!(p.len(), 102);
        assert!(p[..6].iter().all(|&b| b == 0xFF));
        assert!(p[6..].chunks(6).all(|c| c == [1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn valid_mac_is_strict_colon_form_for_the_relay() {
        assert!(valid_mac("AA:BB:CC:DD:EE:FF"));
        assert!(valid_mac("aa:bb:cc:dd:ee:ff"));
        assert!(!valid_mac("aa:bb:cc:dd:ee:ff;rm"));
        assert!(!valid_mac("aa-bb-cc-dd-ee-ff"));
        assert!(!valid_mac("aabbccddeeff"));
        assert!(!valid_mac("../etc/passwd"));
        assert!(!valid_mac("AA:BB:CC:DD:EE:FF\n"));
    }

    #[test]
    fn format_mac_is_uppercase_colon_form() {
        assert_eq!(format_mac([0x02, 0x00, 0x5E, 0x10, 0x20, 0x0f]), "02:00:5E:10:20:0F");
    }

    #[test]
    fn auto_routes_direct_on_lan_relay_when_away() {
        assert_eq!(routes(WakeMethod::Auto, true, true), vec![WakeRoute::Direct]);
        assert_eq!(routes(WakeMethod::Auto, false, true), vec![WakeRoute::Relay]);
        assert_eq!(routes(WakeMethod::Auto, false, false), vec![WakeRoute::Direct]);
        assert_eq!(routes(WakeMethod::Direct, false, true), vec![WakeRoute::Direct]);
        assert_eq!(routes(WakeMethod::ProxmoxSsh, true, true), vec![WakeRoute::Relay]);
    }

    #[tokio::test]
    async fn send_direct_delivers_the_packet_to_a_local_listener() {
        let rx = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = rx.local_addr().unwrap().port();
        send_direct([1, 2, 3, 4, 5, 6], &["127.0.0.1".to_string()], port).await.unwrap();
        let mut buf = [0u8; 200];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv(&mut buf)).await.unwrap().unwrap();
        assert_eq!(&buf[..n], magic_packet([1, 2, 3, 4, 5, 6]).as_slice());
    }
}
