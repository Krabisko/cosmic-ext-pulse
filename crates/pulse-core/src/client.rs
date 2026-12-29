//! Typed client for the `pulsed` D-Bus service. The app and the applet use this and nothing else to reach the daemon.
use crate::actions::{Action, ActionResult};
use crate::api::{HistoryView, ScriptKind};
use crate::backup::ImportReport;
use crate::connectors::Guest;
use crate::discover::Found;
use crate::ipc::MachineStatus;
use crate::model::{Homelab, Machine};
use crate::phone_backup::{Row as PhoneRow, Run as PhoneRun, Status as PhoneStatus};
use serde::de::DeserializeOwned;
use std::collections::HashMap;

pub const BUS_NAME: &str = "com.krabisko.PulseDesktop";
pub const OBJECT_PATH: &str = "/com/krabisko/PulseDesktop";
pub const INTERFACE: &str = "com.krabisko.PulseDesktop1";

#[zbus::proxy(interface = "com.krabisko.PulseDesktop1", default_service = "com.krabisko.PulseDesktop", default_path = "/com/krabisko/PulseDesktop")]
pub trait Pulse {
    fn status(&self) -> zbus::Result<String>;
    fn refresh(&self) -> zbus::Result<()>;
    fn machines(&self) -> zbus::Result<String>;
    fn homelabs(&self) -> zbus::Result<String>;
    fn active_lab(&self) -> zbus::Result<i64>;
    fn set_active_lab(&self, id: i64) -> zbus::Result<()>;
    fn put_machine(&self, json: &str) -> zbus::Result<i64>;
    fn delete_machine(&self, id: i64) -> zbus::Result<()>;
    fn put_homelab(&self, json: &str) -> zbus::Result<i64>;
    fn delete_homelab(&self, id: i64) -> zbus::Result<()>;
    fn set_token(&self, id: i64, token: &str) -> zbus::Result<()>;
    fn has_token(&self, id: i64) -> zbus::Result<bool>;
    fn public_keys(&self) -> zbus::Result<String>;
    fn regenerate_key(&self, role: &str) -> zbus::Result<String>;
    fn setup_script(&self, kind: &str, user: &str, nic: &str) -> zbus::Result<String>;
    fn reset_host_key(&self, id: i64) -> zbus::Result<()>;
    fn forget_certificate(&self, id: i64) -> zbus::Result<()>;
    fn history(&self, id: i64, since_ms: i64) -> zbus::Result<String>;
    fn wake(&self, id: i64) -> zbus::Result<String>;
    fn suspend(&self, id: i64) -> zbus::Result<String>;
    fn list_actions(&self, id: i64) -> zbus::Result<String>;
    fn show_action(&self, id: i64, name: &str) -> zbus::Result<String>;
    fn run_action(&self, id: i64, name: &str) -> zbus::Result<String>;
    fn guests(&self, id: i64) -> zbus::Result<String>;
    fn guest_power(&self, id: i64, guest_json: &str, op: &str) -> zbus::Result<String>;
    fn pause_dns(&self, seconds: u32) -> zbus::Result<String>;
    fn scan(&self) -> zbus::Result<String>;
    fn import_backup(&self, json: &str) -> zbus::Result<String>;
    fn export_backup(&self) -> zbus::Result<String>;
    fn silence_for_hours(&self, hours: u32) -> zbus::Result<()>;
    fn setting(&self, key: &str) -> zbus::Result<String>;
    fn set_setting(&self, key: &str, value: &str) -> zbus::Result<()>;
    fn phone_backup_status(&self) -> zbus::Result<String>;
    fn phone_backup_history(&self) -> zbus::Result<String>;
    fn phone_backup_dir(&self) -> zbus::Result<String>;
    fn phone_backup_set_dir(&self, path: &str) -> zbus::Result<()>;
    fn phone_backup_start(&self) -> zbus::Result<()>;
    fn phone_backup_stop(&self) -> zbus::Result<()>;
    fn phone_backup_open(&self) -> zbus::Result<()>;
    fn phone_backup_verify(&self) -> zbus::Result<()>;
    fn phone_backup_restore_list(&self) -> zbus::Result<()>;
    fn phone_backup_browse(&self, folder: &str) -> zbus::Result<String>;
    fn phone_backup_toggle(&self, path: &str) -> zbus::Result<()>;
    fn phone_backup_delete(&self) -> zbus::Result<()>;
    fn phone_backup_restore(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn status_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn alert_raised(&self, title: String, body: String) -> zbus::Result<()>;
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{0}")]
    Daemon(String),
    #[error("could not read the daemon's reply: {0}")]
    Reply(String),
}

fn de<T: DeserializeOwned>(s: zbus::Result<String>) -> Result<T, ClientError> {
    let s = s.map_err(map_err)?;
    serde_json::from_str(&s).map_err(|e| ClientError::Reply(e.to_string()))
}

fn map_err(e: zbus::Error) -> ClientError {
    match e {
        zbus::Error::MethodError(_, Some(m), _) => ClientError::Daemon(m),
        zbus::Error::FDO(b) => ClientError::Daemon(match *b { zbus::fdo::Error::Failed(m) => m, other => other.to_string() }),
        other => ClientError::Daemon(other.to_string()),
    }
}

pub struct Client { pub proxy: PulseProxy<'static> }

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Client") }
}

impl Client {
    pub async fn new(conn: &zbus::Connection) -> Result<Client, ClientError> {
        Ok(Client { proxy: PulseProxy::new(conn).await.map_err(map_err)? })
    }

    /// Connects to the session bus.
    pub async fn session() -> Result<Client, ClientError> {
        Self::new(&zbus::Connection::session().await.map_err(map_err)?).await
    }

    pub async fn status(&self) -> Result<Vec<MachineStatus>, ClientError> { de(self.proxy.status().await) }
    pub async fn refresh(&self) -> Result<(), ClientError> { self.proxy.refresh().await.map_err(map_err) }
    pub async fn machines(&self) -> Result<Vec<Machine>, ClientError> { de(self.proxy.machines().await) }
    pub async fn homelabs(&self) -> Result<Vec<Homelab>, ClientError> { de(self.proxy.homelabs().await) }
    pub async fn active_lab(&self) -> Result<i64, ClientError> { self.proxy.active_lab().await.map_err(map_err) }
    pub async fn set_active_lab(&self, id: i64) -> Result<(), ClientError> { self.proxy.set_active_lab(id).await.map_err(map_err) }
    pub async fn put_machine(&self, m: &Machine) -> Result<i64, ClientError> { self.proxy.put_machine(&serde_json::to_string(m).unwrap()).await.map_err(map_err) }
    pub async fn delete_machine(&self, id: i64) -> Result<(), ClientError> { self.proxy.delete_machine(id).await.map_err(map_err) }
    pub async fn put_homelab(&self, h: &Homelab) -> Result<i64, ClientError> { self.proxy.put_homelab(&serde_json::to_string(h).unwrap()).await.map_err(map_err) }
    pub async fn delete_homelab(&self, id: i64) -> Result<(), ClientError> { self.proxy.delete_homelab(id).await.map_err(map_err) }
    /// An empty token removes it.
    pub async fn set_token(&self, id: i64, token: &str) -> Result<(), ClientError> { self.proxy.set_token(id, token).await.map_err(map_err) }
    pub async fn has_token(&self, id: i64) -> Result<bool, ClientError> { self.proxy.has_token(id).await.map_err(map_err) }
    pub async fn public_keys(&self) -> Result<HashMap<String, String>, ClientError> { de(self.proxy.public_keys().await) }
    pub async fn regenerate_key(&self, role: &str) -> Result<String, ClientError> { self.proxy.regenerate_key(role).await.map_err(map_err) }
    pub async fn setup_script(&self, kind: ScriptKind, user: &str, nic: &str) -> Result<String, ClientError> {
        let k = match kind { ScriptKind::Pc => "pc", ScriptKind::Relay => "relay", ScriptKind::Actions => "actions" };
        self.proxy.setup_script(k, user, nic).await.map_err(map_err)
    }
    pub async fn reset_host_key(&self, id: i64) -> Result<(), ClientError> { self.proxy.reset_host_key(id).await.map_err(map_err) }
    pub async fn forget_certificate(&self, id: i64) -> Result<(), ClientError> { self.proxy.forget_certificate(id).await.map_err(map_err) }
    pub async fn history(&self, id: i64, since_ms: i64) -> Result<HistoryView, ClientError> { de(self.proxy.history(id, since_ms).await) }
    pub async fn wake(&self, id: i64) -> Result<String, ClientError> { self.proxy.wake(id).await.map_err(map_err) }
    pub async fn suspend(&self, id: i64) -> Result<String, ClientError> { self.proxy.suspend(id).await.map_err(map_err) }
    pub async fn list_actions(&self, id: i64) -> Result<Vec<Action>, ClientError> { de(self.proxy.list_actions(id).await) }
    pub async fn show_action(&self, id: i64, name: &str) -> Result<String, ClientError> { self.proxy.show_action(id, name).await.map_err(map_err) }
    pub async fn run_action(&self, id: i64, name: &str) -> Result<ActionResult, ClientError> { de(self.proxy.run_action(id, name).await) }
    pub async fn guests(&self, id: i64) -> Result<Vec<Guest>, ClientError> { de(self.proxy.guests(id).await) }
    pub async fn guest_power(&self, id: i64, g: &Guest, op: &str) -> Result<String, ClientError> {
        self.proxy.guest_power(id, &serde_json::to_string(g).unwrap(), op).await.map_err(map_err)
    }
    /// One result per Pi-hole. `None` resumes blocking.
    pub async fn pause_dns(&self, seconds: Option<u32>) -> Result<Vec<String>, ClientError> { de(self.proxy.pause_dns(seconds.unwrap_or(0)).await) }
    pub async fn scan(&self) -> Result<Vec<Found>, ClientError> { de(self.proxy.scan().await) }
    pub async fn import_backup(&self, json: &str) -> Result<ImportReport, ClientError> { de(self.proxy.import_backup(json).await) }
    pub async fn export_backup(&self) -> Result<String, ClientError> { self.proxy.export_backup().await.map_err(map_err) }
    pub async fn setting(&self, key: &str) -> Result<String, ClientError> { self.proxy.setting(key).await.map_err(map_err) }
    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), ClientError> { self.proxy.set_setting(key, value).await.map_err(map_err) }
    pub async fn phone_backup_status(&self) -> Result<PhoneStatus, ClientError> { de(self.proxy.phone_backup_status().await) }
    pub async fn phone_backup_history(&self) -> Result<Vec<PhoneRun>, ClientError> { de(self.proxy.phone_backup_history().await) }
    pub async fn phone_backup_dir(&self) -> Result<String, ClientError> { self.proxy.phone_backup_dir().await.map_err(map_err) }
    pub async fn phone_backup_set_dir(&self, path: &str) -> Result<(), ClientError> { self.proxy.phone_backup_set_dir(path).await.map_err(map_err) }
    pub async fn phone_backup_start(&self) -> Result<(), ClientError> { self.proxy.phone_backup_start().await.map_err(map_err) }
    pub async fn phone_backup_stop(&self) -> Result<(), ClientError> { self.proxy.phone_backup_stop().await.map_err(map_err) }
    pub async fn phone_backup_open(&self) -> Result<(), ClientError> { self.proxy.phone_backup_open().await.map_err(map_err) }
    pub async fn phone_backup_verify(&self) -> Result<(), ClientError> { self.proxy.phone_backup_verify().await.map_err(map_err) }
    pub async fn phone_backup_restore_list(&self) -> Result<(), ClientError> { self.proxy.phone_backup_restore_list().await.map_err(map_err) }
    pub async fn phone_backup_browse(&self, folder: &str) -> Result<Vec<PhoneRow>, ClientError> { de(self.proxy.phone_backup_browse(folder).await) }
    pub async fn phone_backup_toggle(&self, path: &str) -> Result<(), ClientError> { self.proxy.phone_backup_toggle(path).await.map_err(map_err) }
    pub async fn phone_backup_delete(&self) -> Result<(), ClientError> { self.proxy.phone_backup_delete().await.map_err(map_err) }
    pub async fn phone_backup_restore(&self) -> Result<(), ClientError> { self.proxy.phone_backup_restore().await.map_err(map_err) }
    /// 0 clears the silence.
    pub async fn silence_for_hours(&self, hours: u32) -> Result<(), ClientError> { self.proxy.silence_for_hours(hours).await.map_err(map_err) }
}
