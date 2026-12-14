//! Network side of the connectors: one status line per service, Proxmox guests and power, Pi-hole pause, ARP names.
use crate::connectors::{self, ConnError, Connector, Guest};
use crate::http::{Http, host_port, pinned_tls_config};
use crate::model::Machine;
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

/// Short text for the dashboard, or a short error such as "wrong token". None when the machine has no connector. Never fails.
pub async fn summary(http: &Http, m: &Machine, token: Option<&str>) -> Option<String> {
    let c = Connector::from_name(&m.connector)?;
    let token = token.map(str::trim).unwrap_or("");
    if c.needs_token() && token.is_empty() { return Some(format!("{}: no token yet", c.label())); }
    let base = connectors::base_url(c, &m.host, &m.connector_url);
    Some(match fetch(http, c, &base, token, &m.host).await {
        Ok(line) => line,
        Err(ConnError::Http(404)) if c == Connector::Truenas => "TrueNAS: API not found (needs a newer version)".into(),
        Err(ConnError::Http(401 | 403)) => format!("{}: wrong token", c.label()),
        Err(ConnError::Http(code)) => format!("{}: HTTP {code}", c.label()),
        Err(_) => format!("{}: no answer", c.label()),
    })
}

fn val(text: &str) -> Result<Value, ConnError> { serde_json::from_str(text).map_err(|_| ConnError::Parse) }
fn plural(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }

async fn fetch(http: &Http, c: Connector, base: &str, token: &str, own_host: &str) -> Result<String, ConnError> {
    match c {
        Connector::Pihole => pihole(http, base, token).await,
        Connector::Jellyfin => {
            let v = val(&http.get(&format!("{base}/Sessions"), &[("X-Emby-Token", token)]).await?)?;
            let n = v.as_array().ok_or(ConnError::Parse)?.iter().filter(|s| s.get("NowPlayingItem").is_some()).count();
            Ok(if n == 0 { "Jellyfin: idle".into() } else { format!("Jellyfin: {n} streaming") })
        }
        Connector::Plex => {
            let v = val(&http.get(&format!("{base}/status/sessions"), &[("X-Plex-Token", token), ("Accept", "application/json")]).await?)?;
            let n = v.pointer("/MediaContainer/size").and_then(Value::as_u64).unwrap_or(0);
            Ok(if n == 0 { "Plex: idle".into() } else { format!("Plex: {n} streaming") })
        }
        Connector::HomeAssistant => {
            let v = val(&http.get(&format!("{base}/api/states"), &[("Authorization", &format!("Bearer {token}"))]).await?)?;
            let states = v.as_array().ok_or(ConnError::Parse)?;
            let bad = states.iter().filter(|s| s.get("state").and_then(Value::as_str) == Some("unavailable")).count();
            Ok(format!("{} entities", states.len()) + &if bad > 0 { format!(" · {bad} unavailable") } else { String::new() })
        }
        Connector::Sonarr | Connector::Radarr => {
            let h = [("X-Api-Key", token)];
            let q = val(&http.get(&format!("{base}/api/v3/queue/status"), &h).await?)?;
            let queued = q.get("totalCount").and_then(Value::as_u64).unwrap_or(0);
            let issues = val(&http.get(&format!("{base}/api/v3/health"), &h).await?)?.as_array().ok_or(ConnError::Parse)?.len();
            Ok(format!("{}: {queued} queued", c.label()) + &if issues > 0 { format!(" · {}", plural(issues, "health issue", "health issues")) } else { String::new() })
        }
        Connector::Nut => {
            let (h, p) = connectors::nut_target(base, own_host, c.default_port());
            nut(&h, p).await
        }
        Connector::Proxmox => Ok(connectors::proxmox_line(&guests_at(http, base, token).await?)),
        Connector::Opnsense => connectors::opnsense_line(&http.get(&format!("{base}/api/routes/gateway/status"), &[("Authorization", &basic(token))]).await?),
        Connector::Truenas => {
            let (pools, alerts) = truenas(http, base, token).await?;
            connectors::truenas_line(&pools, &alerts)
        }
    }
}

fn basic(token: &str) -> String {
    use base64::Engine;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(token))
}

async fn guests_at(http: &Http, base: &str, token: &str) -> Result<Vec<Guest>, ConnError> {
    connectors::parse_guests(&http.get(&format!("{base}/api2/json/cluster/resources?type=vm"), &[("Authorization", &format!("PVEAPIToken={token}"))]).await?)
}

/// Every VM and container on the cluster. Needs an API token with audit rights.
pub async fn proxmox_guests(http: &Http, m: &Machine, token: &str) -> Result<Vec<Guest>, ConnError> {
    guests_at(http, &connectors::base_url(Connector::Proxmox, &m.host, &m.connector_url), token).await
}

/// `op` is start, shutdown, reboot or stop. Returns Proxmox's reply (the task id).
pub async fn proxmox_power(http: &Http, m: &Machine, token: &str, g: &Guest, op: &str) -> Result<String, ConnError> {
    let path = connectors::power_path(&g.node, &g.kind, g.vmid, op)?;
    let base = connectors::base_url(Connector::Proxmox, &m.host, &m.connector_url);
    http.post(&format!("{base}{path}"), "", &[("Authorization", &format!("PVEAPIToken={token}"))]).await
}

/// IP to name from the router's ARP table, so the LAN scan can name hosts without reverse DNS. Empty on any failure.
pub async fn arp_names(http: &Http, m: &Machine, token: &str) -> std::collections::HashMap<String, String> {
    let base = if m.connector_url.trim().is_empty() { format!("https://{}", m.host) } else { m.connector_url.trim().trim_end_matches('/').to_string() };
    match http.get(&format!("{base}/api/diagnostics/interface/search_arp"), &[("Authorization", &basic(token))]).await {
        Ok(t) => connectors::parse_arp(&t).unwrap_or_default(),
        Err(_) => Default::default(),
    }
}

/// v6: log in for a session, run `v6`, log out (sessions are limited). v5 has no sessions: `v5` with the token in the query.
async fn pihole_session<T, F5, F6>(http: &Http, base: &str, token: &str, v5: F5, v6: F6) -> Result<T, ConnError>
where
    F5: AsyncFnOnce() -> Result<T, ConnError>,
    F6: AsyncFnOnce(String) -> Result<T, ConnError>,
{
    let login = http.post(&format!("{base}/api/auth"), &json!({ "password": token }).to_string(), &[]).await;
    let body = match login {
        Ok(b) => b,
        Err(ConnError::Http(404)) => return v5().await,
        Err(e) => return Err(e),
    };
    let sid = val(&body)?.pointer("/session/sid").and_then(Value::as_str).map(str::to_string).ok_or(ConnError::Http(401))?;
    let r = v6(sid.clone()).await;
    let _ = http.request(Method::DELETE, &format!("{base}/api/auth"), &[("sid", &sid)], None).await;
    r
}

fn pihole_line(total: Option<u64>, pct: Option<f64>) -> String {
    format!("Pi-hole: {} queries", total.map_or("?".to_string(), |t| t.to_string())) + &pct.map_or(String::new(), |p| format!(" · {p:.0}% blocked"))
}

async fn pihole(http: &Http, base: &str, token: &str) -> Result<String, ConnError> {
    pihole_session(http, base, token,
        async || {
            let o = val(&http.get(&format!("{base}/admin/api.php?summaryRaw&auth={token}"), &[]).await?)?;
            Ok(pihole_line(o.get("dns_queries_today").and_then(Value::as_u64), o.get("ads_percentage_today").and_then(Value::as_f64)))
        },
        async |sid: String| {
            let o = val(&http.get(&format!("{base}/api/stats/summary"), &[("sid", &sid)]).await?)?;
            Ok(pihole_line(o.pointer("/queries/total").and_then(Value::as_u64), o.pointer("/queries/percent_blocked").and_then(Value::as_f64)))
        }).await
}

/// Pause blocking on a Pi-hole for `seconds`, or resume it when None. Never fails; returns "ok" or a short error.
pub async fn pihole_pause(http: &Http, m: &Machine, token: &str, seconds: Option<u32>) -> String {
    let base = if m.connector_url.trim().is_empty() { format!("http://{}:80", m.host) } else { m.connector_url.trim().trim_end_matches('/').to_string() };
    let r = pihole_session(http, &base, token,
        async || http.get(&format!("{base}/admin/api.php?{}&auth={token}", seconds.map_or("enable".to_string(), |s| format!("disable={s}"))), &[]).await.map(|_| ()),
        async |sid: String| {
            let body = match seconds { None => r#"{"blocking":true}"#.to_string(), Some(s) => format!(r#"{{"blocking":false,"timer":{s}}}"#) };
            http.post(&format!("{base}/api/dns/blocking"), &body, &[("sid", &sid)]).await.map(|_| ())
        }).await;
    match r { Ok(()) => "ok".into(), Err(e) => format!("{}: {e}", m.name) }
}

/// NUT speaks a plain text protocol on port 3493 and needs no login. Reports the first UPS.
async fn nut(host: &str, port: u16) -> Result<String, ConnError> {
    let net = |e: std::io::Error| ConnError::Network(e.to_string());
    let t = Duration::from_secs(2);
    let s = timeout(t, TcpStream::connect((host, port))).await.map_err(|_| ConnError::Network("timeout".into()))?.map_err(net)?;
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r).lines();
    async fn ask(w: &mut tokio::net::tcp::OwnedWriteHalf, r: &mut tokio::io::Lines<BufReader<tokio::net::tcp::OwnedReadHalf>>, cmd: &str, t: Duration, until_end: bool) -> Result<Vec<String>, ConnError> {
        let net = |e: std::io::Error| ConnError::Network(e.to_string());
        w.write_all(format!("{cmd}\n").as_bytes()).await.map_err(net)?;
        let mut out = Vec::new();
        loop {
            let l = timeout(t, r.next_line()).await.map_err(|_| ConnError::Network("timeout".into()))?.map_err(net)?;
            let Some(l) = l else { break };
            let done = l.starts_with("ERR") || if until_end { l.starts_with("END LIST") } else { l.starts_with("VAR ") };
            out.push(l);
            if done { break; }
            if out.len() > 64 { return Err(ConnError::Parse); }
        }
        Ok(out)
    }
    let list = ask(&mut w, &mut r, "LIST UPS", t, true).await?;
    let Some(ups) = list.iter().find_map(|l| l.strip_prefix("UPS ").and_then(|x| x.split(' ').next())).map(str::to_string) else { return Ok("UPS: none found".into()) };
    if !ups.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) { return Err(ConnError::Parse); }
    let mut var = async |name: &str| -> Result<Option<String>, ConnError> {
        let l = ask(&mut w, &mut r, &format!("GET VAR {ups} {name}"), t, false).await?;
        Ok(l.iter().find(|l| l.starts_with("VAR ")).and_then(|l| l.split_once('"')).and_then(|(_, rest)| rest.rsplit_once('"')).map(|(v, _)| v.to_string()))
    };
    let status = var("ups.status").await?.map_or("?".to_string(), |s| if s.starts_with("OL") { "on mains".into() } else if s.starts_with("OB") { "ON BATTERY".into() } else { s });
    let mut parts = vec![format!("UPS: {status}")];
    if let Some(c) = var("battery.charge").await? { parts.push(format!("{c}%")); }
    if let Some(rt) = var("battery.runtime").await?.and_then(|s| s.parse::<u64>().ok()) { parts.push(format!("{} min left", rt / 60)); }
    Ok(parts.join(" · "))
}

/// Pools and alerts as JSON text, over the JSON-RPC WebSocket (REST is gone in newer TrueNAS). Same certificate rule as `Http`.
async fn truenas(http: &Http, base: &str, token: &str) -> Result<(String, String), ConnError> {
    let url = format!("ws{}/api/current", base.strip_prefix("http").unwrap_or(base));
    if base.starts_with("https") {
        match truenas_rpc(&url, token, None).await {
            Err(WsFail::Tls) => {}
            other => return other.map_err(WsFail::conn),
        }
        let key = host_port(&reqwest::Url::parse(base).map_err(|_| ConnError::Parse)?);
        return truenas_rpc(&url, token, Some(pinned_tls_config(http.db(), key))).await.map_err(WsFail::conn);
    }
    truenas_rpc(&url, token, None).await.map_err(WsFail::conn)
}

enum WsFail { Tls, Conn(ConnError) }
impl WsFail { fn conn(self) -> ConnError { match self { WsFail::Tls => ConnError::Network("certificate not accepted".into()), WsFail::Conn(c) => c } } }

/// Logs in with the API key, then asks `pool.query` and `alert.list`. A refused key is `Http(401)`.
async fn truenas_rpc(url: &str, token: &str, pinned: Option<rustls::ClientConfig>) -> Result<(String, String), WsFail> {
    use tokio_tungstenite::{Connector as WsConn, connect_async_tls_with_config, tungstenite::Error as WsErr};
    let connector = pinned.map(|c| WsConn::Rustls(std::sync::Arc::new(c)));
    let run = async {
        let (mut ws, _) = connect_async_tls_with_config(url, None, false, connector).await.map_err(|e| match e {
            WsErr::Tls(_) => WsFail::Tls,
            WsErr::Http(r) => WsFail::Conn(ConnError::Http(r.status().as_u16())),
            e => { let m = e.to_string(); if m.to_lowercase().contains("certificate") { WsFail::Tls } else { WsFail::Conn(ConnError::Network(m)) } }
        })?;
        let send = |id: u32, method: &str, params: Value| Message::text(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
        let io = |e: WsErr| WsFail::Conn(ConnError::Network(e.to_string()));
        ws.send(send(1, "auth.login_with_api_key", json!([token]))).await.map_err(io)?;
        let (mut pools, mut alerts) = (None, None);
        while let Some(m) = ws.next().await {
            let Message::Text(t) = m.map_err(io)? else { continue };
            let v: Value = serde_json::from_str(t.as_str()).map_err(|_| WsFail::Conn(ConnError::Parse))?;
            let Some(id) = v.get("id").and_then(Value::as_u64) else { continue };
            match id {
                1 if v.get("result") != Some(&Value::Bool(true)) => return Err(WsFail::Conn(ConnError::Http(401))),
                1 => {
                    ws.send(send(2, "pool.query", json!([]))).await.map_err(io)?;
                    ws.send(send(3, "alert.list", json!([]))).await.map_err(io)?;
                }
                _ if v.get("error").is_some() => return Err(WsFail::Conn(ConnError::Http(500))),
                2 => pools = v.get("result").map(Value::to_string),
                3 => alerts = v.get("result").map(Value::to_string),
                _ => {}
            }
            if let (Some(p), Some(a)) = (&pools, &alerts) { let _ = ws.close(None).await; return Ok((p.clone(), a.clone())); }
        }
        Err(WsFail::Conn(ConnError::Network("connection closed".into())))
    };
    timeout(Duration::from_secs(6), run).await.map_err(|_| WsFail::Conn(ConnError::Network("timeout".into())))?
}
