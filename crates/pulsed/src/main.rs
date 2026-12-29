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
    let demo = std::env::var_os("PULSE_DEMO").is_some();
    let dir = data_dir();
    let (db, secrets): (Arc<Db>, Arc<dyn pulse_core::secrets::SecretStore>) = if demo {
        (Arc::new(Db::open_memory()?), Arc::new(pulse_core::secrets::MemoryStore::default()))
    } else {
        std::fs::create_dir_all(&dir)?;
        (Arc::new(Db::open(&dir.join("pulse.db"))?), Arc::new(SecretService))
    };
    let engine = Arc::new(Engine::new(db, secrets));
    let api = Arc::new(Api::new(engine));
    let refresh = Arc::new(Notify::new());
    let service = pulsed::Service::new(api.clone(), refresh.clone());
    let phone = service.phone();
    let conn = zbus::connection::Builder::session()
        .name(BUS_NAME)
        .serve_at(OBJECT_PATH, service)
        .build()
        .await
        .map_err(|e| format!("could not start (is pulsed already running?): {e}"))?;
    if demo {
        eprintln!("pulsed: DEMO mode on {BUS_NAME} (in-memory data, no network checks)");
        pulsed::demo::seed(&api);
        let start = std::time::Instant::now();
        loop {
            api.set_status(pulsed::demo::statuses(&api, start.elapsed().as_secs_f32(), pulsed::now_ms()));
            pulsed::announce_status(&conn).await;
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(1)) => {}, _ = refresh.notified() => {} }
        }
    }
    eprintln!("pulsed: serving {BUS_NAME}, data in {}", dir.display());
    // Phone backup needs a private runtime folder for its socket.
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let socket = PathBuf::from(runtime).join("pulse-phone.sock");
        let (serve, path) = (phone.clone(), socket.clone());
        tokio::spawn(async move { if let Err(e) = serve.serve(path).await { eprintln!("pulsed: phone backup socket: {e}"); } });
        tokio::spawn(phone.watch(socket));
    }
    pulsed::scheduler(conn, api, refresh, Duration::from_secs(30)).await;
    Ok(())
}
