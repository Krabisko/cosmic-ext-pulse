//! Reachability: ping, falling back to a TCP connect.
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::time::timeout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method { Ping, Tcp }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach { Up { latency_ms: u64, method: Method }, Down }

/// Round-trip time from one line of `ping` output, rounded to whole ms.
pub fn parse_ping_ms(output: &str) -> Option<u64> {
    let i = output.find("time")?;
    let rest = output[i + 4..].trim_start_matches(['=', '<']).trim_start();
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    num.parse::<f64>().ok().map(|v| v.round() as u64)
}

async fn ping(host: &str, timeout_ms: u64) -> Option<u64> {
    if host.starts_with('-') { return None; }
    let wait = timeout_ms.div_ceil(1000).max(1).to_string();
    let run = Command::new("ping").args(["-c", "1", "-W", &wait, "-n", host]).kill_on_drop(true).output();
    let out = timeout(Duration::from_millis(timeout_ms + 1500), run).await.ok()?.ok()?;
    if !out.status.success() { return None; }
    Some(parse_ping_ms(&String::from_utf8_lossy(&out.stdout)).unwrap_or(0))
}

async fn tcp(host: &str, port: u16, timeout_ms: u64) -> Option<u64> {
    if port == 0 { return None; }
    let start = Instant::now();
    timeout(Duration::from_millis(timeout_ms), TcpStream::connect((host, port))).await.ok()?.ok()?;
    Some(start.elapsed().as_millis() as u64)
}

/// One TCP connect: a quick yes or no for choosing between two addresses.
pub async fn tcp_up(host: &str, port: u16, timeout_ms: u64) -> bool {
    tcp(host, port, timeout_ms).await.is_some()
}

/// Ping first; if it is blocked, missing or unanswered, try a TCP connect on `port`.
pub async fn check(host: &str, port: u16, timeout_ms: u64) -> Reach {
    if let Some(ms) = ping(host, timeout_ms).await { return Reach::Up { latency_ms: ms, method: Method::Ping }; }
    if let Some(ms) = tcp(host, port, timeout_ms).await { return Reach::Up { latency_ms: ms, method: Method::Tcp }; }
    Reach::Down
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ping_ms_reads_time_equals_and_less_than() {
        assert_eq!(parse_ping_ms("64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.6 ms"), Some(13));
        assert_eq!(parse_ping_ms("64 bytes from h: time<1 ms"), Some(1));
        assert_eq!(parse_ping_ms("Request timeout"), None);
    }

    #[tokio::test]
    async fn tcp_up_true_for_listener_false_for_closed_port() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(tcp_up("127.0.0.1", port, 500).await);
        // Port 1 (tcpmux) has no listener; a freed ephemeral port could be reused by a parallel test.
        assert!(!tcp_up("127.0.0.1", 1, 500).await);
        assert!(!tcp_up("127.0.0.1", 0, 500).await);
    }

    #[tokio::test]
    async fn check_falls_back_to_tcp_and_reports_down_when_nothing_answers() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(matches!(check("127.0.0.1", port, 1500).await, Reach::Up { .. }));
        // 192.0.2.0/24 is TEST-NET-1: never answers.
        assert_eq!(check("192.0.2.1", 9, 300).await, Reach::Down);
    }
}
