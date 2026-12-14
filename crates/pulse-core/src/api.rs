//! What the daemon offers to the app and the applet. Everything is validated here; errors are short strings meant for the user.
use crate::actions::Action;
use crate::backup::{self, ImportReport};
use crate::connectors::{Connector, Guest};
use crate::discover::{self, Found};
use crate::engine::{Engine, Round};
use crate::history::{self, Check, Incident};
use crate::ipc::MachineStatus;
use crate::model::{Homelab, Machine};
use crate::scripts;
use crate::secrets::SecretStore;
use crate::services;
use crate::ssh::keys::{self, KeyRole};
use crate::ssh::known_hosts;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub type ApiResult<T> = Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String { err.to_string() }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptKind { Pc, Relay, Actions }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryView { pub uptime_pct: Option<f64>, pub incidents: Vec<Incident>, pub checks: Vec<Check> }

pub struct Api {
    pub engine: Arc<Engine>,
    latest: RwLock<Vec<MachineStatus>>,
}

/// `[A-Za-z0-9._:-]`, up to 253 characters: hostnames, IPv4 and IPv6 literals.
fn valid_host(h: &str) -> bool {
    !h.is_empty() && h.len() <= 253 && h.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

pub fn validate_machine(m: &Machine) -> ApiResult<()> {
    if m.name.trim().is_empty() { return Err("The machine needs a name".into()); }
    if !valid_host(m.host.trim()) { return Err("The address is not valid".into()); }
    if !m.alt_host.is_empty() && !valid_host(m.alt_host.trim()) { return Err("The away address is not valid".into()); }
    if !m.mac.trim().is_empty() && crate::wake::parse_mac(&m.mac).is_none() { return Err("The MAC address should look like AA:BB:CC:DD:EE:FF".into()); }
    if !m.ssh_user.is_empty() && !scripts::valid_user(&m.ssh_user) { return Err("The SSH user may only have lowercase letters, digits, - and _".into()); }
    if m.ssh_port == 0 { return Err("The SSH port is not valid".into()); }
    if !m.term_user.is_empty() && !scripts::valid_user(&m.term_user) { return Err("The terminal user may only have lowercase letters, digits, - and _".into()); }
    if !m.connector.is_empty() && Connector::from_name(&m.connector).is_none() { return Err("Unknown service".into()); }
    Ok(())
}

impl Api {
    pub fn new(engine: Arc<Engine>) -> Api { Api { engine, latest: RwLock::new(Vec::new()) } }

    fn db(&self) -> &crate::db::Db { self.engine.db() }
    fn secrets(&self) -> &dyn SecretStore { &**self.engine.secrets() }

    // ---- status ----
    pub fn status(&self) -> Vec<MachineStatus> { self.latest.read().unwrap().clone() }

    /// Replaces the latest statuses without checking anything (demo mode).
    pub fn set_status(&self, s: Vec<MachineStatus>) { *self.latest.write().unwrap() = s; }

    pub async fn refresh(&self, now: i64) -> Round {
        let r = self.engine.run_round(now).await;
        *self.latest.write().unwrap() = r.statuses.clone();
        r
    }

    // ---- machines and homelabs ----
    pub fn machines(&self) -> ApiResult<Vec<Machine>> { self.db().machines_in(self.engine.active_lab()).map_err(e) }
    pub fn homelabs(&self) -> ApiResult<Vec<Homelab>> { self.db().homelabs().map_err(e) }

    pub fn put_machine(&self, mut m: Machine) -> ApiResult<i64> {
        validate_machine(&m)?;
        m.name = m.name.trim().into();
        m.host = m.host.trim().into();
        if m.homelab_id == 0 { m.homelab_id = self.engine.active_lab(); }
        if self.db().homelab(m.homelab_id).map_err(e)?.is_none() { return Err("No such homelab".into()); }
        let id = self.db().put_machine(&m).map_err(e)?;
        self.engine.forget_service(id);
        Ok(id)
    }

    pub fn delete_machine(&self, id: i64) -> ApiResult<()> {
        let _ = self.secrets().delete(&format!("svc_{id}"));
        self.engine.forget_service(id);
        self.db().delete_machine(id).map_err(e)
    }

    pub fn put_homelab(&self, h: Homelab) -> ApiResult<i64> {
        if h.name.trim().is_empty() { return Err("The homelab needs a name".into()); }
        if !h.relay_user.is_empty() && !scripts::valid_user(&h.relay_user) { return Err("The relay user is not valid".into()); }
        if !h.relay_nic.is_empty() && !scripts::valid_nic(&h.relay_nic) { return Err("The relay network card name is not valid".into()); }
        self.db().put_homelab(&h).map_err(e)
    }

    /// Deletes the homelab, its machines, their tokens and history. The last homelab cannot be deleted.
    pub fn delete_homelab(&self, id: i64) -> ApiResult<()> {
        let labs = self.homelabs()?;
        if labs.len() <= 1 { return Err("The last homelab cannot be deleted".into()); }
        for m in self.db().machines_in(id).map_err(e)? { let _ = self.secrets().delete(&format!("svc_{}", m.id)); }
        if self.engine.active_lab() == id {
            let next = labs.iter().find(|l| l.id != id).map(|l| l.id).unwrap_or(1);
            self.set_active_lab(next)?;
        }
        self.db().delete_homelab(id).map_err(e)
    }

    pub fn set_active_lab(&self, id: i64) -> ApiResult<()> {
        if self.db().homelab(id).map_err(e)?.is_none() { return Err("No such homelab".into()); }
        self.db().set_setting("active_lab", &id.to_string()).map_err(e)
    }

    // ---- tokens, keys, scripts ----
    /// `None` removes the token. The shape is checked for services that have a fixed format.
    pub fn set_token(&self, id: i64, token: Option<&str>) -> ApiResult<()> {
        let m = self.db().machine(id).map_err(e)?.ok_or("No such machine")?;
        let name = format!("svc_{id}");
        match token.map(str::trim).filter(|t| !t.is_empty()) {
            None => self.secrets().delete(&name).map_err(e)?,
            Some(t) => {
                if let Some(c) = Connector::from_name(&m.connector) && let Some(problem) = c.token_problem(t) { return Err(problem.into()); }
                self.secrets().put(&name, t.as_bytes()).map_err(e)?;
            }
        }
        self.engine.forget_service(id);
        Ok(())
    }

    pub fn has_token(&self, id: i64) -> bool { self.secrets().get(&format!("svc_{id}")).ok().flatten().is_some() }

    pub fn public_keys(&self) -> ApiResult<HashMap<String, String>> {
        KeyRole::ALL.iter().map(|r| Ok((r.id().to_string(), keys::public_line(self.secrets(), *r).map_err(e)?))).collect()
    }

    /// Makes a new pair for one role. The servers need the new setup script run again.
    pub fn regenerate_key(&self, role: KeyRole) -> ApiResult<String> {
        let r = keys::regenerate(self.secrets(), role).map_err(e);
        self.engine.forget_keys();
        r
    }

    pub fn setup_script(&self, kind: ScriptKind, user: &str, nic: &str) -> ApiResult<String> {
        let k = self.public_keys()?;
        match kind {
            ScriptKind::Pc => scripts::pc(user, &k["suspend"], &k["stats"]),
            ScriptKind::Relay => scripts::relay(user, if nic.is_empty() { "vmbr0" } else { nic }, &k["wake"], &k["stats"]),
            ScriptKind::Actions => scripts::actions(user, &k["actions"]),
        }.ok_or_else(|| "The user or network card name is not valid".to_string())
    }

    pub fn reset_host_key(&self, id: i64) -> ApiResult<()> {
        let m = self.db().machine(id).map_err(e)?.ok_or("No such machine")?;
        for h in [&m.host, &m.alt_host].into_iter().filter(|h| !h.is_empty()) { known_hosts::reset_pin(self.db(), &format!("{h}:{}", m.ssh_port)); }
        Ok(())
    }

    pub fn forget_certificate(&self, id: i64) -> ApiResult<()> {
        let m = self.db().machine(id).map_err(e)?.ok_or("No such machine")?;
        let c = Connector::from_name(&m.connector).ok_or("This machine has no service")?;
        self.engine.http().forget_certificate(&crate::connectors::base_url(c, &m.host, &m.connector_url));
        self.engine.forget_service(id);
        Ok(())
    }

    // ---- settings (shared by the app and the applet) ----
    /// Only keys that start with `ui.` are readable and writable from outside the daemon.
    pub fn setting(&self, key: &str) -> ApiResult<String> {
        if !key.starts_with("ui.") { return Err("unknown setting".into()); }
        Ok(self.db().setting(key).map_err(e)?.unwrap_or_default())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> ApiResult<()> {
        if !key.starts_with("ui.") || key.len() > 64 || value.len() > 16_384 { return Err("unknown setting".into()); }
        self.db().set_setting(key, value).map_err(e)
    }

    // ---- history ----
    pub fn history(&self, id: i64, since_ms: i64) -> ApiResult<HistoryView> {
        let checks = self.db().checks_since(id, since_ms).map_err(e)?;
        Ok(HistoryView { uptime_pct: history::uptime_pct(&checks, since_ms), incidents: history::incidents(&checks), checks })
    }

    // ---- commands ----
    pub async fn wake(&self, id: i64) -> ApiResult<String> { self.engine.wake(id).await.map_err(e) }
    pub async fn suspend(&self, id: i64) -> ApiResult<String> { self.engine.suspend(id).await.map_err(e) }
    pub async fn list_actions(&self, id: i64) -> ApiResult<Vec<Action>> { self.engine.list_actions(id).await.map_err(e) }
    pub async fn show_action(&self, id: i64, name: &str) -> ApiResult<String> { self.engine.show_action(id, name).await.map_err(e) }
    pub async fn run_action(&self, id: i64, name: &str) -> ApiResult<crate::actions::ActionResult> { self.engine.run_action(id, name).await.map_err(e) }

    fn token_of(&self, id: i64) -> String {
        self.secrets().get(&format!("svc_{id}")).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    pub async fn guests(&self, id: i64) -> ApiResult<Vec<Guest>> {
        let m = self.db().machine(id).map_err(e)?.ok_or("No such machine")?;
        services::proxmox_guests(self.engine.http(), &m, &self.token_of(id)).await.map_err(e)
    }

    pub async fn guest_power(&self, id: i64, guest: &Guest, op: &str) -> ApiResult<String> {
        let m = self.db().machine(id).map_err(e)?.ok_or("No such machine")?;
        services::proxmox_power(self.engine.http(), &m, &self.token_of(id), guest, op).await.map_err(e)
    }

    /// Pauses (or with None resumes) blocking on every Pi-hole in the active homelab. One result per Pi-hole.
    pub async fn pause_dns(&self, seconds: Option<u32>) -> Vec<String> {
        let mut out = Vec::new();
        for m in self.machines().unwrap_or_default().into_iter().filter(|m| m.connector == "PIHOLE") {
            out.push(services::pihole_pause(self.engine.http(), &m, &self.token_of(m.id), seconds).await);
        }
        out
    }

    pub async fn scan(&self) -> ApiResult<Vec<Found>> {
        let mut names = HashMap::new();
        for m in self.machines()?.into_iter().filter(|m| m.connector == "OPNSENSE") {
            names.extend(services::arp_names(self.engine.http(), &m, &self.token_of(m.id)).await);
        }
        discover::scan_lan(self.engine.http(), &names).await.ok_or_else(|| "No local network address found".to_string())
    }

    // ---- backup ----
    pub fn import_backup(&self, json: &str) -> ApiResult<ImportReport> {
        let report = backup::import_phone_backup(json, self.db(), self.engine.active_lab()).map_err(e)?;
        for id in &report.reset_ids {
            let _ = self.secrets().delete(&format!("svc_{id}"));
            let _ = self.db().delete_checks_for(*id);
            self.engine.forget_service(*id);
        }
        Ok(report)
    }

    pub fn export_backup(&self) -> ApiResult<String> { backup::export(self.db()).map_err(e) }
}
