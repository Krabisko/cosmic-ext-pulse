mod common;
use common::http::{Resp, serve_http};
use pulse_core::db::Db;
use pulse_core::http::Http;
use pulse_core::model::Machine;
use pulse_core::services;
use std::sync::Arc;

fn http() -> Http { Http::new(Arc::new(Db::open_memory().unwrap())) }
fn m(connector: &str, port: u16) -> Machine {
    Machine { name: "svc".into(), host: "127.0.0.1".into(), connector: connector.into(), connector_url: format!("http://127.0.0.1:{port}"), ..Machine::default() }
}

#[tokio::test]
async fn no_connector_means_no_line() {
    assert_eq!(services::summary(&http(), &Machine::default(), None).await, None);
}

#[tokio::test]
async fn missing_token_says_so_without_any_request() {
    let s = serve_http(|_| Resp::ok("{}")).await;
    assert_eq!(services::summary(&http(), &m("JELLYFIN", s.port), None).await.as_deref(), Some("Jellyfin: no token yet"));
    assert!(s.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn jellyfin_counts_streaming_sessions() {
    let s = serve_http(|r| { assert_eq!(r.headers["x-emby-token"], "tok"); Resp::ok(r#"[{"NowPlayingItem":{}},{},{"NowPlayingItem":{}}]"#) }).await;
    assert_eq!(services::summary(&http(), &m("JELLYFIN", s.port), Some("tok")).await.as_deref(), Some("Jellyfin: 2 streaming"));
}

#[tokio::test]
async fn plex_idle_and_home_assistant_unavailable_count() {
    let s = serve_http(|r| if r.path.starts_with("/status/sessions") { Resp::ok(r#"{"MediaContainer":{"size":0}}"#) } else { Resp::ok(r#"[{"state":"on"},{"state":"unavailable"},{"state":"off"}]"#) }).await;
    assert_eq!(services::summary(&http(), &m("PLEX", s.port), Some("t")).await.as_deref(), Some("Plex: idle"));
    assert_eq!(services::summary(&http(), &m("HOME_ASSISTANT", s.port), Some("t")).await.as_deref(), Some("3 entities · 1 unavailable"));
    assert_eq!(s.seen.lock().unwrap().last().unwrap().headers["authorization"], "Bearer t");
}

#[tokio::test]
async fn sonarr_reports_queue_and_health_issues() {
    let s = serve_http(|r| { assert_eq!(r.headers["x-api-key"], "k"); if r.path.contains("queue") { Resp::ok(r#"{"totalCount":4}"#) } else { Resp::ok(r#"[{"a":1},{"b":2}]"#) } }).await;
    assert_eq!(services::summary(&http(), &m("SONARR", s.port), Some("k")).await.as_deref(), Some("Sonarr: 4 queued · 2 health issues"));
}

#[tokio::test]
async fn proxmox_sends_the_api_token_and_counts_guests() {
    let s = serve_http(|r| { assert_eq!(r.headers["authorization"], "PVEAPIToken=pulse@pve!phone=sec"); Resp::ok(r#"{"data":[{"vmid":1,"node":"pve","type":"qemu","status":"running"},{"vmid":2,"node":"pve","type":"lxc","status":"stopped"}]}"#) }).await;
    assert_eq!(services::summary(&http(), &m("PROXMOX", s.port), Some("pulse@pve!phone=sec")).await.as_deref(), Some("Proxmox: 1/2 guests running"));
}

#[tokio::test]
async fn opnsense_uses_basic_auth_with_the_key_secret_pair() {
    let s = serve_http(|r| { assert_eq!(r.headers["authorization"], "Basic a2V5OnNlY3JldA=="); Resp::ok(r#"{"items":[{"status_translated":"Online"}]}"#) }).await;
    assert_eq!(services::summary(&http(), &m("OPNSENSE", s.port), Some("key:secret")).await.as_deref(), Some("OPNsense: 1/1 gateways online"));
}

#[tokio::test]
async fn errors_become_short_readable_lines() {
    let s401 = serve_http(|_| Resp::status(401)).await;
    assert_eq!(services::summary(&http(), &m("JELLYFIN", s401.port), Some("x")).await.as_deref(), Some("Jellyfin: wrong token"));
    let s500 = serve_http(|_| Resp::status(500)).await;
    assert_eq!(services::summary(&http(), &m("JELLYFIN", s500.port), Some("x")).await.as_deref(), Some("Jellyfin: HTTP 500"));
    assert_eq!(services::summary(&http(), &m("JELLYFIN", 1), Some("x")).await.as_deref(), Some("Jellyfin: no answer"));
    let s404 = serve_http(|_| Resp::status(404)).await;
    assert_eq!(services::summary(&http(), &m("TRUENAS", s404.port), Some("1-x")).await.as_deref(), Some("TrueNAS: API not found (needs a newer version)"));
}

#[tokio::test]
async fn pihole_v6_logs_in_reads_stats_and_logs_out() {
    let s = serve_http(|r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", "/api/auth") => Resp::ok(r#"{"session":{"sid":"SID1"}}"#),
        ("GET", "/api/stats/summary") => { assert_eq!(r.headers["sid"], "SID1"); Resp::ok(r#"{"queries":{"total":1200,"percent_blocked":23.4}}"#) }
        ("DELETE", "/api/auth") => Resp::status(204),
        _ => Resp::status(404),
    }).await;
    assert_eq!(services::summary(&http(), &m("PIHOLE", s.port), Some("pw")).await.as_deref(), Some("Pi-hole: 1200 queries · 23% blocked"));
    assert!(s.seen.lock().unwrap().iter().any(|r| r.method == "DELETE"), "session must be closed");
}

#[tokio::test]
async fn pihole_v5_is_used_when_the_v6_login_is_404() {
    let s = serve_http(|r| if r.path.starts_with("/admin/api.php?summaryRaw") { Resp::ok(r#"{"dns_queries_today":900,"ads_percentage_today":10.2}"#) } else { Resp::status(404) }).await;
    assert_eq!(services::summary(&http(), &m("PIHOLE", s.port), Some("tok")).await.as_deref(), Some("Pi-hole: 900 queries · 10% blocked"));
}

#[tokio::test]
async fn pihole_pause_v6_posts_blocking_off_with_timer_and_resume_turns_it_on() {
    let s = serve_http(|r| match (r.method.as_str(), r.path.as_str()) {
        ("POST", "/api/auth") => Resp::ok(r#"{"session":{"sid":"S"}}"#),
        ("POST", "/api/dns/blocking") => Resp::ok("{}"),
        _ => Resp::status(204),
    }).await;
    let mach = m("PIHOLE", s.port);
    assert_eq!(services::pihole_pause(&http(), &mach, "pw", Some(300)).await, "ok");
    assert_eq!(services::pihole_pause(&http(), &mach, "pw", None).await, "ok");
    let bodies: Vec<String> = s.seen.lock().unwrap().iter().filter(|r| r.path == "/api/dns/blocking").map(|r| r.body.clone()).collect();
    assert_eq!(bodies, vec![r#"{"blocking":false,"timer":300}"#, r#"{"blocking":true}"#]);
}

#[tokio::test]
async fn proxmox_guests_and_power_use_the_validated_path() {
    let s = serve_http(|r| match r.path.as_str() {
        "/api2/json/cluster/resources?type=vm" => Resp::ok(r#"{"data":[{"vmid":100,"name":"a","node":"pve","type":"qemu","status":"stopped"}]}"#),
        "/api2/json/nodes/pve/qemu/100/status/start" => Resp::ok(r#"{"data":"UPID:x"}"#),
        _ => Resp::status(404),
    }).await;
    let mach = m("PROXMOX", s.port);
    let g = services::proxmox_guests(&http(), &mach, "u@pve!t=s").await.unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(services::proxmox_power(&http(), &mach, "u@pve!t=s", &g[0], "start").await.unwrap(), r#"{"data":"UPID:x"}"#);
    assert!(services::proxmox_power(&http(), &mach, "u@pve!t=s", &g[0], "destroy").await.is_err());
}

#[tokio::test]
async fn nut_reports_the_first_ups() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let (r, mut w) = s.into_split();
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(cmd)) = lines.next_line().await {
            let reply = match cmd.as_str() {
                "LIST UPS" => "BEGIN LIST UPS\nUPS apc \"APC\"\nEND LIST UPS\n".to_string(),
                "GET VAR apc ups.status" => "VAR apc ups.status \"OL\"\n".into(),
                "GET VAR apc battery.charge" => "VAR apc battery.charge \"100\"\n".into(),
                "GET VAR apc battery.runtime" => "VAR apc battery.runtime \"1800\"\n".into(),
                _ => "ERR UNKNOWN\n".into(),
            };
            w.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let mach = Machine { host: "127.0.0.1".into(), connector: "NUT".into(), connector_url: format!("127.0.0.1:{port}"), ..Machine::default() };
    assert_eq!(services::summary(&http(), &mach, None).await.as_deref(), Some("UPS: on mains · 100% · 30 min left"));
}

mod truenas {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    async fn rpc<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(stream: S, good_key: &'static str) {
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
            let id = v["id"].clone();
            let reply = match v["method"].as_str().unwrap() {
                "auth.login_with_api_key" => serde_json::json!({"jsonrpc":"2.0","id":id,"result": v["params"][0] == good_key}),
                "pool.query" => serde_json::json!({"jsonrpc":"2.0","id":id,"result":[{"name":"NAS","status":"ONLINE"}]}),
                "alert.list" => serde_json::json!({"jsonrpc":"2.0","id":id,"result":[{"dismissed":false}]}),
                _ => serde_json::json!({"jsonrpc":"2.0","id":id,"error":{}}),
            };
            ws.send(Message::text(reply.to_string())).await.unwrap();
        }
    }

    async fn plain_server() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); tokio::spawn(rpc(s, "1-good")); } });
        port
    }

    fn tm(port: u16, https: bool) -> Machine {
        Machine { name: "nas".into(), host: "127.0.0.1".into(), connector: "TRUENAS".into(), connector_url: format!("{}://127.0.0.1:{port}", if https { "https" } else { "http" }), ..Machine::default() }
    }

    #[tokio::test]
    async fn truenas_logs_in_over_json_rpc_and_reports_pools_and_alerts() {
        let port = plain_server().await;
        assert_eq!(services::summary(&http(), &tm(port, false), Some("1-good")).await.as_deref(), Some("TrueNAS: NAS online · 1 alert"));
    }

    #[tokio::test]
    async fn truenas_refused_key_is_wrong_token() {
        let port = plain_server().await;
        assert_eq!(services::summary(&http(), &tm(port, false), Some("1-bad")).await.as_deref(), Some("TrueNAS: wrong token"));
    }

    #[tokio::test]
    async fn truenas_self_signed_wss_is_pinned_on_first_use() {
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
        let cert = rustls::pki_types::CertificateDer::from(ck.cert.der().to_vec());
        let key = rustls::pki_types::PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(cfg));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let a = acceptor.clone(); tokio::spawn(async move { if let Ok(t) = a.accept(s).await { rpc(t, "1-good").await } }); } });
        let h = http();
        assert_eq!(services::summary(&h, &tm(port, true), Some("1-good")).await.as_deref(), Some("TrueNAS: NAS online · 1 alert"));
        assert_eq!(services::summary(&h, &tm(port, true), Some("1-good")).await.as_deref(), Some("TrueNAS: NAS online · 1 alert"));
    }
}

#[tokio::test]
async fn a_reply_that_is_not_json_becomes_a_short_line_and_never_panics() {
    let s = serve_http(|_| Resp::ok("<html>captive portal</html>")).await;
    for c in ["JELLYFIN", "PLEX", "HOME_ASSISTANT", "SONARR", "PROXMOX", "OPNSENSE", "PIHOLE"] {
        let line = services::summary(&http(), &m(c, s.port), Some("1-x:y@pve!t=s")).await.unwrap();
        assert!(line.ends_with(": no answer") || line.contains("wrong token"), "{c}: {line}");
    }
}

#[tokio::test]
async fn a_token_is_only_sent_to_the_address_the_user_typed_even_when_the_service_redirects() {
    let other = serve_http(|_| Resp::ok("[]")).await;
    let oport = other.port;
    let s = serve_http(move |_| Resp { status: 302, headers: vec![("Location".into(), format!("http://127.0.0.1:{oport}/Sessions"))], body: String::new() }).await;
    let line = services::summary(&http(), &m("JELLYFIN", s.port), Some("secret-token")).await.unwrap();
    assert_eq!(line, "Jellyfin: HTTP 302");
    assert!(other.seen.lock().unwrap().is_empty(), "the token must not reach the redirect target");
}
