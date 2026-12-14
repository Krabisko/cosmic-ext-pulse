//! Reaching the `pulsed` daemon, starting it when it is not running.
use pulse_core::client::Client;
use pulse_core::ipc::MachineStatus;
use pulse_core::model::{Homelab, Machine};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub machines: Vec<Machine>,
    pub homelabs: Vec<Homelab>,
    pub active_lab: i64,
    pub statuses: Vec<MachineStatus>,
    pub metrics_json: String,
    pub tree: bool,
}

fn spawn_daemon() {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("pulsed")));
    for cmd in beside.into_iter().chain(["pulsed".into()]) {
        if std::process::Command::new(&cmd).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok() { return; }
    }
}

/// Connects to the session bus and the daemon; starts `pulsed` once if it is not there.
pub async fn connect() -> Result<Arc<Client>, String> {
    let mut started = false;
    for _ in 0..30 {
        if let Ok(c) = Client::session().await && c.active_lab().await.is_ok() { return Ok(Arc::new(c)); }
        if !started { spawn_daemon(); started = true; }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err("The Pulse background service (pulsed) is not running and could not be started".into())
}

pub async fn snapshot(c: Arc<Client>) -> Result<Snapshot, String> {
    let e = |e: pulse_core::client::ClientError| e.to_string();
    Ok(Snapshot {
        machines: c.machines().await.map_err(e)?,
        homelabs: c.homelabs().await.map_err(e)?,
        active_lab: c.active_lab().await.map_err(e)?,
        statuses: c.status().await.map_err(e)?,
        metrics_json: c.setting("ui.metrics").await.map_err(e)?,
        tree: c.setting("ui.tree").await.map_err(e)? == "1",
    })
}
