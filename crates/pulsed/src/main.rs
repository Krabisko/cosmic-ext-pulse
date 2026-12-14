use pulse_core::api::Api;
use pulse_core::client::{BUS_NAME, OBJECT_PATH};
use pulse_core::db::Db;
use pulse_core::engine::Engine;
use pulse_core::secrets::SecretService;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))).expect("no HOME");
    base.join("homelab-pulse-desktop")
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let db = Arc::new(Db::open(&dir.join("pulse.db"))?);
    let engine = Arc::new(Engine::new(db, Arc::new(SecretService)));
    let api = Arc::new(Api::new(engine));
    let refresh = Arc::new(Notify::new());
    let conn = zbus::connection::Builder::session()?
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, pulsed::Service::new(api.clone(), refresh.clone()))?
        .build()
        .await
        .map_err(|e| format!("could not start (is pulsed already running?): {e}"))?;
    eprintln!("pulsed: serving {BUS_NAME}, data in {}", dir.display());
    pulsed::scheduler(conn, api, refresh, Duration::from_secs(30)).await;
    Ok(())
}
