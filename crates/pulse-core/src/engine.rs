//! One place that runs a check round and the machine commands (wake, suspend, actions). The daemon calls it; the UI never does directly.
use crate::actions::{self, ActionError, ActionResult};
use crate::alerts::{AlertState, Entry, decide_alerts};
use crate::db::Db;
use crate::history;
use crate::http::Http;
use crate::ipc::MachineStatus;
use crate::model::Machine;
use crate::reach::{self, Method, Reach};
use crate::route::route;
use crate::secrets::SecretStore;
use crate::services;
use crate::ssh::exec::{SshError, exec};
use crate::ssh::keys::{KeyError, KeyRole, private_key};
use russh::keys::PrivateKey;
use crate::stats::parse_stats;
use crate::wake::{self, WakeMethod, WakeRoute};
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("no such machine")]
    NoSuchMachine,
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("the MAC address is not valid")]
    BadMac,
    #[error("no wake relay is set up for this homelab")]
    NoRelay,
    #[error("The relay is outdated: run the relay setup script again.")]
    RelayOutdated,
    #[error("the relay said: {0}")]
    Relay(String),
    #[error(transparent)]
    Ssh(#[from] SshError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Action(#[from] ActionError),
    #[error("{0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
}

pub struct Round {
    pub statuses: Vec<MachineStatus>,
    /// Machines that just crossed the alert threshold.
    pub notify: Vec<Entry>,
}

pub struct Engine {
    db: Arc<Db>,
    secrets: Arc<dyn SecretStore>,
    http: Http,
    alerts: Mutex<AlertState>,
    svc_cache: Mutex<HashMap<i64, (i64, String)>>,
    keys: Mutex<HashMap<&'static str, PrivateKey>>,
    tokens: Mutex<HashMap<i64, Option<String>>>,
    /// When the secret store last said it was locked (unix ms): not asked again for `LOCKED_BACKOFF_MS`.
    locked_at: Mutex<Option<i64>>,
}

const SVC_TTL_MS: i64 = 60_000;
const LOCKED_BACKOFF_MS: i64 = 5 * 60_000;

pub(crate) fn now_ms() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }

/// True when the machine is in the same IPv4 subnet as `local` (address, prefix).
pub fn same_subnet(local: (Ipv4Addr, u8), host: &str) -> bool {
    let Ok(h) = host.parse::<Ipv4Addr>() else { return false };
    let mask = if local.1 == 0 { 0 } else { u32::MAX << (32 - local.1.min(32) as u32) };
    u32::from(h) & mask == u32::from(local.0) & mask
}

fn subnet_broadcast(local: (Ipv4Addr, u8)) -> Ipv4Addr {
    let mask = if local.1 == 0 { 0 } else { u32::MAX << (32 - local.1.min(32) as u32) };
    Ipv4Addr::from(u32::from(local.0) | !mask)
}

/// A default route exists: without one the desktop has no network path and failures say nothing about the machines.
fn has_default_route() -> bool {
    std::fs::read_to_string("/proc/net/route").is_ok_and(|t| t.lines().skip(1).any(|l| { let mut c = l.split_whitespace(); c.nth(1) == Some("00000000") }))
}

impl Engine {
    pub fn new(db: Arc<Db>, secrets: Arc<dyn SecretStore>) -> Engine {
        let http = Http::new(db.clone());
        let alerts = db.setting("alert_state").ok().flatten().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        Engine { db, secrets, http, alerts: Mutex::new(alerts), svc_cache: Mutex::new(HashMap::new()), keys: Mutex::new(HashMap::new()), tokens: Mutex::new(HashMap::new()), locked_at: Mutex::new(None) }
    }

    /// The role's private key, read from the secret store once and kept in memory. A locked store is not asked again for five minutes.
    pub fn key(&self, role: KeyRole) -> Result<PrivateKey, EngineError> {
        if let Some(k) = self.keys.lock().unwrap().get(role.id()) { return Ok(k.clone()); }
        let now = crate::engine::now_ms();
        if self.locked_at.lock().unwrap().is_some_and(|t| now - t < LOCKED_BACKOFF_MS) { return Err(KeyError::Secret(crate::secrets::SecretError::Locked).into()); }
        match private_key(&*self.secrets, role) {
            Ok(k) => { self.keys.lock().unwrap().insert(role.id(), k.clone()); Ok(k) }
            Err(e) => {
                if matches!(e, KeyError::Secret(crate::secrets::SecretError::Locked)) { *self.locked_at.lock().unwrap() = Some(now); }
                Err(e.into())
            }
        }
    }

    /// Forget the cached keys (after one was regenerated).
    pub fn forget_keys(&self) { self.keys.lock().unwrap().clear(); *self.locked_at.lock().unwrap() = None; }

    pub fn db(&self) -> &Arc<Db> { &self.db }
    pub fn http(&self) -> &Http { &self.http }
    pub fn secrets(&self) -> &Arc<dyn SecretStore> { &self.secrets }

    pub fn active_lab(&self) -> i64 {
        self.db.setting("active_lab").ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(1)
    }

    pub fn silence_until(&self, ms: i64) { let _ = self.db.set_setting("silence_until", &ms.to_string()); }

    fn silenced(&self, now: i64) -> bool {
        self.db.setting("silence_until").ok().flatten().and_then(|v| v.parse::<i64>().ok()).is_some_and(|until| until > now)
    }

    /// Checks every machine of the active homelab, records history, and decides alerts. `now` is unix milliseconds.
    pub async fn run_round(&self, now: i64) -> Round {
        let machines = self.db.machines_in(self.active_lab()).unwrap_or_default();
        let statuses = futures_util::future::join_all(machines.iter().map(|m| self.check_one(m, now))).await;
        let path_ok = has_default_route() && statuses.iter().any(|s| s.up);
        if path_ok {
            for s in &statuses { let _ = history::record(&self.db, s.id, s.up, now); }
            let _ = self.db.prune_checks(now - history::KEEP_MS);
        }
        let alerting: HashSet<i64> = machines.iter().filter(|m| m.alert).map(|m| m.id).collect();
        let entries: Vec<Entry> = statuses.iter().map(|s| Entry { id: s.id, name: s.name.clone(), up: s.up }).collect();
        let notify = {
            let mut st = self.alerts.lock().unwrap();
            let n = decide_alerts(&entries, &alerting, path_ok, &mut st, self.silenced(now));
            if let Ok(j) = serde_json::to_string(&*st) { let _ = self.db.set_setting("alert_state", &j); }
            n
        };
        Round { statuses, notify }
    }

    pub async fn check_one(&self, m: &Machine, now: i64) -> MachineStatus {
        let host = route(m).await;
        let mut st = MachineStatus { id: m.id, name: m.name.clone(), up: false, latency_ms: None, method: None, stats: None, service: None, via_away: host != m.host, checked_at: now, error: None };
        if let Reach::Up { latency_ms, method } = reach::check(&host, m.check_port, 2000).await {
            st.up = true;
            st.latency_ms = Some(latency_ms);
            st.method = Some(if method == Method::Ping { "ping" } else { "tcp" }.into());
        } else {
            return st;
        }
        if !m.ssh_user.trim().is_empty() {
            match self.stats_of(m, &host).await {
                Ok(s) => {
                    if m.specs.is_empty() && let Some(sp) = &s.specs { let _ = self.db.set_specs_if_blank(m.id, sp); }
                    st.stats = Some(s);
                }
                Err(e) => st.error = Some(e.to_string()),
            }
        }
        st.service = self.service_line(m, &host, now).await;
        st
    }

    async fn stats_of(&self, m: &Machine, host: &str) -> Result<crate::stats::Stats, EngineError> {
        let key = self.key(KeyRole::Stats)?;
        let out = exec(self.db.clone(), host, m.ssh_port, &m.ssh_user, &key, "stats", Duration::from_secs(3)).await?;
        parse_stats(&out.stdout).ok_or(EngineError::Io("the machine's pulse-stats gave no readable line".into()))
    }

    /// Services are read at most once a minute: the dashboard polls faster than that.
    async fn service_line(&self, m: &Machine, host: &str, now: i64) -> Option<String> {
        if m.connector.is_empty() { return None; }
        if let Some((at, line)) = self.svc_cache.lock().unwrap().get(&m.id) && now - at < SVC_TTL_MS { return Some(line.clone()); }
        let token = self.token(m.id);
        let mut routed = m.clone();
        if routed.connector_url.trim().is_empty() { routed.host = host.to_string(); }
        let line = services::summary(&self.http, &routed, token.as_deref()).await?;
        self.svc_cache.lock().unwrap().insert(m.id, (now, line.clone()));
        Some(line)
    }

    /// The service token for a machine, read from the secret store once. A missing token is remembered too.
    fn token(&self, id: i64) -> Option<String> {
        if let Some(t) = self.tokens.lock().unwrap().get(&id) { return t.clone(); }
        let now = now_ms();
        if self.locked_at.lock().unwrap().is_some_and(|t| now - t < LOCKED_BACKOFF_MS) { return None; }
        match self.secrets.get(&format!("svc_{id}")) {
            Ok(v) => { let t = v.map(|b| String::from_utf8_lossy(&b).into_owned()); self.tokens.lock().unwrap().insert(id, t.clone()); t }
            Err(crate::secrets::SecretError::Locked) => { *self.locked_at.lock().unwrap() = Some(now); None }
            Err(_) => None,
        }
    }

    /// Drops the remembered service line and token so a new token or address shows its result now.
    pub fn forget_service(&self, id: i64) { self.svc_cache.lock().unwrap().remove(&id); self.tokens.lock().unwrap().remove(&id); }

    fn machine(&self, id: i64) -> Result<Machine, EngineError> {
        self.db.machine(id)?.ok_or(EngineError::NoSuchMachine)
    }

    pub async fn suspend(&self, id: i64) -> Result<String, EngineError> {
        let m = self.machine(id)?;
        if !m.can_suspend() { return Err(EngineError::Unsupported("Suspend needs a MAC address and an SSH user on this machine")); }
        let host = route(&m).await;
        let key = self.key(KeyRole::Suspend)?;
        // The machine may drop the link before reporting an exit status; that counts as success once the command was accepted.
        let out = exec(self.db.clone(), &host, m.ssh_port, &m.ssh_user, &key, "suspend", Duration::from_secs(8)).await?;
        match out.code {
            Some(0) | None => Ok(format!("{} is going to sleep", m.name)),
            Some(c) => Err(EngineError::Relay(format!("exit status {c}: {}", out.stderr.lines().next().unwrap_or("").trim()))),
        }
    }

    pub async fn wake(&self, id: i64) -> Result<String, EngineError> {
        let m = self.machine(id)?;
        if !m.can_wake() { return Err(EngineError::Unsupported("Wake needs a MAC address on this machine")); }
        let mac = wake::parse_mac(&m.mac).ok_or(EngineError::BadMac)?;
        let lab = self.db.homelab(m.homelab_id)?.unwrap_or_default();
        let method = match lab.wake_method.as_str() { "DIRECT" => WakeMethod::Direct, "PROXMOX_SSH" => WakeMethod::ProxmoxSsh, _ => WakeMethod::Auto };
        let local = crate::discover::local_address().await;
        let on_lan = local.is_some_and(|l| same_subnet(l, &m.host));
        let relay_ok = !lab.relay_host.trim().is_empty();
        let mut last = Err(EngineError::NoRelay);
        for r in wake::routes(method, on_lan, relay_ok) {
            last = match r {
                WakeRoute::Direct => {
                    let mut targets: Vec<String> = lab.wol_broadcast.split([',', ' ']).filter(|t| !t.is_empty()).map(str::to_string).collect();
                    if targets.is_empty() {
                        if let Some(l) = local { targets.push(subnet_broadcast(l).to_string()); }
                        targets.push("255.255.255.255".into());
                    }
                    wake::send_direct(mac, &targets, lab.wol_port).await.map(|_| format!("Wake packet broadcast to {}", m.name)).map_err(|e| EngineError::Io(e.to_string()))
                }
                WakeRoute::Relay => self.wake_relay(&m, mac, &lab).await,
            };
            if last.is_ok() { break; }
        }
        last
    }

    async fn wake_relay(&self, m: &Machine, mac: [u8; 6], lab: &crate::model::Homelab) -> Result<String, EngineError> {
        if lab.relay_host.trim().is_empty() { return Err(EngineError::NoRelay); }
        let mac_s = wake::format_mac(mac);
        let key = self.key(KeyRole::Wake)?;
        let out = exec(self.db.clone(), &lab.relay_host, lab.relay_port, &lab.relay_user, &key, &mac_s, Duration::from_secs(8)).await?;
        if out.code.unwrap_or(1) != 0 { return Err(EngineError::Relay(out.stderr.lines().next().unwrap_or("it failed").trim().to_string())); }
        if out.stdout.contains(&format!("pulse-wake ok {mac_s}")) {
            Ok(format!("Wake packet sent through the relay to {} ({mac_s})", m.name))
        } else {
            Err(EngineError::RelayOutdated)
        }
    }

    async fn actions_target(&self, id: i64) -> Result<(Machine, String, russh::keys::PrivateKey), EngineError> {
        let m = self.machine(id)?;
        if !m.actions || m.ssh_user.trim().is_empty() { return Err(EngineError::Unsupported("One-tap actions are not set up on this machine")); }
        let host = route(&m).await;
        let key = self.key(KeyRole::Actions)?;
        Ok((m, host, key))
    }

    pub async fn list_actions(&self, id: i64) -> Result<Vec<actions::Action>, EngineError> {
        let (m, host, key) = self.actions_target(id).await?;
        Ok(actions::Target { db: self.db.clone(), host: &host, port: m.ssh_port, user: &m.ssh_user, key: &key }.list().await?)
    }

    pub async fn show_action(&self, id: i64, name: &str) -> Result<String, EngineError> {
        let (m, host, key) = self.actions_target(id).await?;
        Ok(actions::Target { db: self.db.clone(), host: &host, port: m.ssh_port, user: &m.ssh_user, key: &key }.show(name).await?)
    }

    pub async fn run_action(&self, id: i64, name: &str) -> Result<ActionResult, EngineError> {
        actions::run_command(name).map_err(ActionError::from)?;
        let (m, host, key) = self.actions_target(id).await?;
        Ok(actions::Target { db: self.db.clone(), host: &host, port: m.ssh_port, user: &m.ssh_user, key: &key }.run(name).await?)
    }
}
