//! The `pulsed` service: owns checks, alerts and history, and serves them over D-Bus to the app and the applet.
pub mod demo;

use pulse_core::api::{Api, ApiResult, ScriptKind};
use pulse_core::client::{INTERFACE, OBJECT_PATH};
use pulse_core::connectors::Guest;
use pulse_core::model::{Homelab, Machine};
use pulse_core::phone_backup::PhoneBackup;
use pulse_core::ssh::keys::KeyRole;
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use zbus::fdo;

pub struct Service {
    api: Arc<Api>,
    refresh: Arc<Notify>,
    phone: Arc<PhoneBackup>,
}

impl Service {
    pub fn new(api: Arc<Api>, refresh: Arc<Notify>) -> Service {
        let phone = PhoneBackup::new("adb", api.engine.db().clone(), api.engine.secrets().clone());
        Service { api, refresh, phone }
    }
    pub fn phone(&self) -> Arc<PhoneBackup> { self.phone.clone() }
}

fn f<T>(r: ApiResult<T>) -> fdo::Result<T> { r.map_err(fdo::Error::Failed) }
fn json<T: Serialize>(v: &T) -> fdo::Result<String> { serde_json::to_string(v).map_err(|e| fdo::Error::Failed(e.to_string())) }
fn parse<T: serde::de::DeserializeOwned>(s: &str) -> fdo::Result<T> { serde_json::from_str(s).map_err(|e| fdo::Error::Failed(format!("bad request: {e}"))) }

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[zbus::interface(name = "com.krabisko.PulseDesktop1")]
impl Service {
    async fn status(&self) -> fdo::Result<String> { json(&self.api.status()) }
    async fn refresh(&self) { self.refresh.notify_one(); }
    async fn machines(&self) -> fdo::Result<String> { json(&f(self.api.machines())?) }
    async fn homelabs(&self) -> fdo::Result<String> { json(&f(self.api.homelabs())?) }
    async fn active_lab(&self) -> i64 { self.api.engine.active_lab() }
    async fn set_active_lab(&self, id: i64) -> fdo::Result<()> { f(self.api.set_active_lab(id))?; self.refresh.notify_one(); Ok(()) }
    async fn put_machine(&self, json: &str) -> fdo::Result<i64> { let id = f(self.api.put_machine(parse::<Machine>(json)?))?; self.refresh.notify_one(); Ok(id) }
    async fn delete_machine(&self, id: i64) -> fdo::Result<()> { f(self.api.delete_machine(id))?; self.refresh.notify_one(); Ok(()) }
    async fn put_homelab(&self, json: &str) -> fdo::Result<i64> { f(self.api.put_homelab(parse::<Homelab>(json)?)) }
    async fn delete_homelab(&self, id: i64) -> fdo::Result<()> { f(self.api.delete_homelab(id)) }
    async fn set_token(&self, id: i64, token: &str) -> fdo::Result<()> { f(self.api.set_token(id, Some(token))) }
    async fn has_token(&self, id: i64) -> bool { self.api.has_token(id) }
    async fn public_keys(&self) -> fdo::Result<String> { json(&f(self.api.public_keys())?) }
    async fn regenerate_key(&self, role: &str) -> fdo::Result<String> {
        let role = KeyRole::ALL.into_iter().find(|r| r.id() == role).ok_or_else(|| fdo::Error::Failed("unknown key".into()))?;
        f(self.api.regenerate_key(role))
    }
    async fn setup_script(&self, kind: &str, user: &str, nic: &str) -> fdo::Result<String> {
        let k = match kind { "pc" => ScriptKind::Pc, "relay" => ScriptKind::Relay, "actions" => ScriptKind::Actions, _ => return Err(fdo::Error::Failed("unknown script".into())) };
        f(self.api.setup_script(k, user, nic))
    }
    async fn reset_host_key(&self, id: i64) -> fdo::Result<()> { f(self.api.reset_host_key(id)) }
    async fn forget_certificate(&self, id: i64) -> fdo::Result<()> { f(self.api.forget_certificate(id)) }
    async fn history(&self, id: i64, since_ms: i64) -> fdo::Result<String> { json(&f(self.api.history(id, since_ms))?) }
    async fn wake(&self, id: i64) -> fdo::Result<String> { f(self.api.wake(id).await) }
    async fn suspend(&self, id: i64) -> fdo::Result<String> { f(self.api.suspend(id).await) }
    async fn list_actions(&self, id: i64) -> fdo::Result<String> { json(&f(self.api.list_actions(id).await)?) }
    async fn show_action(&self, id: i64, name: &str) -> fdo::Result<String> { f(self.api.show_action(id, name).await) }
    async fn run_action(&self, id: i64, name: &str) -> fdo::Result<String> { json(&f(self.api.run_action(id, name).await)?) }
    async fn guests(&self, id: i64) -> fdo::Result<String> { json(&f(self.api.guests(id).await)?) }
    async fn guest_power(&self, id: i64, guest_json: &str, op: &str) -> fdo::Result<String> { f(self.api.guest_power(id, &parse::<Guest>(guest_json)?, op).await) }
    /// 0 resumes blocking.
    async fn pause_dns(&self, seconds: u32) -> fdo::Result<String> { json(&self.api.pause_dns((seconds > 0).then_some(seconds)).await) }
    async fn scan(&self) -> fdo::Result<String> { json(&f(self.api.scan().await)?) }
    async fn import_backup(&self, json_text: &str) -> fdo::Result<String> { let r = f(self.api.import_backup(json_text))?; self.refresh.notify_one(); json(&r) }
    async fn export_backup(&self) -> fdo::Result<String> { f(self.api.export_backup()) }
    /// 0 clears the silence.
    async fn silence_for_hours(&self, hours: u32) { self.api.engine.silence_until(if hours == 0 { 0 } else { now_ms() + hours as i64 * 3_600_000 }); }

    async fn setting(&self, key: &str) -> fdo::Result<String> { f(self.api.setting(key)) }
    async fn set_setting(&self, key: &str, value: &str) -> fdo::Result<()> { f(self.api.set_setting(key, value)) }

    async fn phone_backup_status(&self) -> fdo::Result<String> { json(&self.phone.status()) }
    async fn phone_backup_history(&self) -> fdo::Result<String> { json(&self.phone.history()) }
    async fn phone_backup_dir(&self) -> String { self.phone.dir() }
    async fn phone_backup_set_dir(&self, path: &str) -> fdo::Result<()> { f(self.phone.set_dir(path)) }
    async fn phone_backup_start(&self) -> fdo::Result<()> { f(self.phone.start()) }
    async fn phone_backup_stop(&self) { self.phone.stop() }
    async fn phone_backup_open(&self) -> fdo::Result<()> { f(self.phone.open_on_phone().await) }
    async fn phone_backup_verify(&self) -> fdo::Result<()> { f(self.phone.verify()) }
    async fn phone_backup_restore_list(&self) -> fdo::Result<()> { f(self.phone.restore_list()) }
    async fn phone_backup_browse(&self, folder: &str) -> fdo::Result<String> { json(&self.phone.browse(folder)) }
    async fn phone_backup_toggle(&self, path: &str) { self.phone.toggle(path) }
    /// Only asks: the delete itself needs the fingerprint on the phone.
    async fn phone_backup_delete(&self) -> fdo::Result<()> { f(self.phone.request_delete().await) }
    async fn phone_backup_restore(&self) -> fdo::Result<()> { f(self.phone.restore()) }

    #[zbus(signal)]
    async fn status_changed(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn alert_raised(emitter: &zbus::object_server::SignalEmitter<'_>, title: String, body: String) -> zbus::Result<()>;
}

/// Announces fresh statuses to clients.
pub async fn announce_status(conn: &zbus::Connection) {
    if let Ok(i) = conn.object_server().interface::<_, Service>(OBJECT_PATH).await { let _ = Service::status_changed(i.signal_emitter()).await; }
}

/// Best effort desktop notification through the standard freedesktop service.
async fn desktop_notify(conn: &zbus::Connection, title: &str, body: &str) {
    let Ok(p) = zbus::Proxy::new(conn, "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications").await else { return };
    let hints: std::collections::HashMap<&str, zbus::Variant> = [("urgency", zbus::Variant::U8(2))].into();
    let _: zbus::Result<u32> = p.call("Notify", &("Pulse", 0u32, "network-wired-disconnected-symbolic", title, body, Vec::<&str>::new(), hints, 0i32)).await;
}

/// Runs a check round now and then every `interval`, or sooner when `refresh` is notified. Never returns.
pub async fn scheduler(conn: zbus::Connection, api: Arc<Api>, refresh: Arc<Notify>, interval: Duration) {
    let iface = conn.object_server().interface::<_, Service>(OBJECT_PATH).await.ok();
    let _ = INTERFACE;
    loop {
        let round = api.refresh(now_ms()).await;
        if let Some(i) = &iface {
            let _ = Service::status_changed(i.signal_emitter()).await;
            if let Some((title, body)) = pulse_core::alerts::notification(&round.notify) {
                let _ = Service::alert_raised(i.signal_emitter(), title.clone(), body.clone()).await;
                desktop_notify(&conn, &title, &body).await;
            }
        }
        tokio::select! { _ = tokio::time::sleep(interval) => {}, _ = refresh.notified() => {} }
    }
}
