use pulse_core::api::{Api, ScriptKind};
use pulse_core::client::{BUS_NAME, Client, ClientError};
use pulse_core::db::Db;
use pulse_core::engine::Engine;
use pulse_core::model::Machine;
use pulse_core::secrets::MemoryStore;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

struct Bus { child: Child, addr: String }
impl Drop for Bus { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

fn bus() -> Option<Bus> {
    let mut child = Command::new("dbus-daemon").args(["--session", "--nofork", "--print-address=1"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut addr = String::new();
    BufReader::new(child.stdout.take()?).read_line(&mut addr).ok()?;
    Some(Bus { child, addr: addr.trim().to_string() })
}

struct Rig { _bus: Bus, client: Client, _server: zbus::Connection }

async fn rig() -> Option<Rig> {
    let bus = bus()?;
    let api = Arc::new(Api::new(Arc::new(Engine::new(Arc::new(Db::open_memory().unwrap()), Arc::new(MemoryStore::default())))));
    let refresh = Arc::new(Notify::new());
    let server = zbus::connection::Builder::address(bus.addr.as_str()).name(BUS_NAME).serve_at(pulse_core::client::OBJECT_PATH, pulsed::Service::new(api.clone(), refresh.clone())).build().await.unwrap();
    tokio::spawn(pulsed::scheduler(server.clone(), api, refresh, Duration::from_secs(3600)));
    let cconn = zbus::connection::Builder::address(bus.addr.as_str()).build().await.unwrap();
    Some(Rig { client: Client::new(&cconn).await.unwrap(), _server: server, _bus: bus })
}

fn mach(name: &str, port: u16) -> Machine { Machine { name: name.into(), host: "127.0.0.1".into(), check_port: port, ..Machine::default() } }

#[tokio::test]
async fn machines_round_trip_and_daemon_errors_reach_the_client_as_text() {
    let Some(r) = rig().await else { return };
    let id = r.client.put_machine(&mach("Atlas", 22)).await.unwrap();
    let list = r.client.machines().await.unwrap();
    assert_eq!((list.len(), list[0].id, list[0].name.as_str()), (1, id, "Atlas"));
    let err = r.client.put_machine(&Machine { host: "bad host;rm".into(), ..mach("x", 22) }).await.unwrap_err();
    assert!(matches!(&err, ClientError::Daemon(m) if m == "The address is not valid"), "{err:?}");
    r.client.delete_machine(id).await.unwrap();
    assert!(r.client.machines().await.unwrap().is_empty());
}

#[tokio::test]
async fn refresh_runs_a_round_and_status_reports_it_with_a_signal() {
    use futures_util::StreamExt;
    let Some(r) = rig().await else { return };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let id = r.client.put_machine(&mach("Local", port)).await.unwrap();
    let mut changed = r.client.proxy.receive_status_changed().await.unwrap();
    r.client.refresh().await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), changed.next()).await.expect("StatusChanged signal");
    let s = r.client.status().await.unwrap();
    assert_eq!((s[0].id, s[0].up), (id, true));
}

#[tokio::test]
async fn token_scripts_keys_and_backup_work_over_the_bus() {
    let Some(r) = rig().await else { return };
    let id = r.client.put_machine(&Machine { connector: "PROXMOX".into(), ..mach("pve", 8006) }).await.unwrap();
    assert!(matches!(r.client.set_token(id, "wrong").await, Err(ClientError::Daemon(_))));
    r.client.set_token(id, "pulse@pve!phone=abc").await.unwrap();
    assert!(r.client.has_token(id).await.unwrap());
    r.client.set_token(id, "").await.unwrap();
    assert!(!r.client.has_token(id).await.unwrap());
    let keys = r.client.public_keys().await.unwrap();
    let script = r.client.setup_script(ScriptKind::Pc, "pulsesleep", "").await.unwrap();
    assert!(script.contains(&keys["suspend"]));
    let json = r.client.export_backup().await.unwrap();
    let report = r.client.import_backup(&json).await.unwrap();
    assert_eq!(report.machines, 1);
}

#[tokio::test]
async fn history_homelabs_and_active_lab_are_reachable() {
    let Some(r) = rig().await else { return };
    let id = r.client.put_machine(&mach("a", 22)).await.unwrap();
    let h = r.client.history(id, 0).await.unwrap();
    assert!(h.checks.is_empty());
    assert_eq!(r.client.homelabs().await.unwrap().len(), 1);
    assert_eq!(r.client.active_lab().await.unwrap(), 1);
    assert!(r.client.set_active_lab(99).await.is_err());
    assert!(r.client.delete_homelab(1).await.is_err(), "the last homelab stays");
}

#[tokio::test]
async fn ui_settings_are_stored_by_the_daemon_and_other_keys_are_refused() {
    let Some(r) = rig().await else { return };
    assert_eq!(r.client.setting("ui.metrics").await.unwrap(), "");
    r.client.set_setting("ui.metrics", "[\"cpu\"]").await.unwrap();
    assert_eq!(r.client.setting("ui.metrics").await.unwrap(), "[\"cpu\"]");
    assert!(r.client.set_setting("active_lab", "2").await.is_err(), "internal keys are not reachable");
    assert!(r.client.setting("silence_until").await.is_err());
}

#[tokio::test]
async fn phone_backup_status_is_readable_and_a_bad_folder_is_refused() {
    let Some(r) = rig().await else { return };
    assert_eq!(r.client.phone_backup_status().await.unwrap().state, "idle");
    assert!(r.client.phone_backup_set_dir("/no/such/folder").await.is_err());
    assert_eq!(r.client.phone_backup_dir().await.unwrap(), "");
}
