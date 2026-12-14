//! Home or away address.
use crate::model::Machine;
use crate::reach::tcp_up;

/// Home address first with a 500 ms TCP probe; when it does not answer (away from home) use `alt_host`.
pub async fn route(m: &Machine) -> String {
    if m.alt_host.trim().is_empty() || tcp_up(&m.host, m.check_port, 500).await { m.host.clone() } else { m.alt_host.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Machine;

    fn m(host: &str, alt: &str, port: u16) -> Machine {
        Machine { host: host.into(), alt_host: alt.into(), check_port: port, ..Machine::default() }
    }

    #[tokio::test]
    async fn no_away_address_means_home_address() {
        assert_eq!(route(&m("192.0.2.1", "", 22)).await, "192.0.2.1");
    }

    #[tokio::test]
    async fn home_address_that_answers_is_used() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(route(&m("127.0.0.1", "10.8.0.2", port)).await, "127.0.0.1");
    }

    #[tokio::test]
    async fn dead_home_address_switches_to_away_address() {
        assert_eq!(route(&m("192.0.2.1", "10.8.0.2", 22)).await, "10.8.0.2");
    }
}
