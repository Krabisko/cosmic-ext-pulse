mod common;
use common::http::{Resp, serve_http};
use pulse_core::api::{Api, ScriptKind};
use pulse_core::db::Db;
use pulse_core::model::{Homelab, Machine};
use pulse_core::secrets::{MemoryStore, SecretStore};
use std::sync::Arc;

fn api() -> (Api, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::default());
    (Api::new(Arc::new(pulse_core::engine::Engine::new(Arc::new(Db::open_memory().unwrap()), store.clone()))), store)
}
fn mach(name: &str) -> Machine { Machine { name: name.into(), host: "10.0.0.5".into(), check_port: 22, ..Machine::default() } }

#[test]
fn machine_validation_blocks_what_would_reach_a_root_script_or_the_relay() {
    let (a, _) = api();
    assert!(a.put_machine(mach("Ok")).is_ok());
    assert!(a.put_machine(Machine { name: " ".into(), ..mach("") }).is_err());
    assert!(a.put_machine(Machine { host: "".into(), ..mach("x") }).is_err());
    assert!(a.put_machine(Machine { mac: "aa:bb;reboot".into(), ..mach("x") }).is_err());
    assert!(a.put_machine(Machine { mac: "AA:BB:CC:DD:EE:FF".into(), ..mach("x") }).is_ok());
    assert!(a.put_machine(Machine { ssh_user: "Root User".into(), ..mach("x") }).is_err());
    assert!(a.put_machine(Machine { ssh_user: "pulsesleep".into(), ..mach("x") }).is_ok());
    assert!(a.put_machine(Machine { host: "bad host;rm".into(), ..mach("x") }).is_err());
    assert!(a.put_machine(Machine { ssh_port: 0, ..mach("x") }).is_err());
}

#[test]
fn tokens_are_checked_stored_in_the_secret_store_and_removed_with_the_machine() {
    let (a, store) = api();
    let id = a.put_machine(Machine { connector: "PROXMOX".into(), ..mach("pve") }).unwrap();
    assert!(a.set_token(id, Some("not-a-proxmox-token")).is_err());
    a.set_token(id, Some("pulse@pve!phone=abc")).unwrap();
    assert_eq!(store.get(&format!("svc_{id}")).unwrap().unwrap(), b"pulse@pve!phone=abc");
    a.delete_machine(id).unwrap();
    assert_eq!(store.get(&format!("svc_{id}")).unwrap(), None);
}

#[test]
fn backup_import_drops_tokens_and_history_of_machines_that_now_point_elsewhere() {
    let (a, store) = api();
    let id = a.put_machine(Machine { connector: "JELLYFIN".into(), ..mach("jf") }).unwrap();
    a.set_token(id, Some("key")).unwrap();
    a.engine.db().insert_check(id, 1, true).unwrap();
    let json = format!(r#"{{"version":2,"settings":{{}},"servers":[{{"id":{id},"name":"jf","host":"10.9.9.9","type":"MEDIA","checkPort":8096,"connector":"JELLYFIN"}}],"labs":[]}}"#);
    let report = a.import_backup(&json).unwrap();
    assert_eq!(report.reset_ids, vec![id]);
    assert_eq!(store.get(&format!("svc_{id}")).unwrap(), None);
    assert!(a.engine.db().checks_since(id, 0).unwrap().is_empty());
}

#[test]
fn public_keys_are_stable_and_the_setup_scripts_carry_them() {
    let (a, _) = api();
    let k1 = a.public_keys().unwrap();
    assert_eq!(k1, a.public_keys().unwrap());
    assert_eq!(k1.len(), 4);
    let pc = a.setup_script(ScriptKind::Pc, "pulsesleep", "").unwrap();
    assert!(pc.contains(&k1["suspend"]) && pc.contains(&k1["stats"]));
    let relay = a.setup_script(ScriptKind::Relay, "pulsewake", "vmbr0").unwrap();
    assert!(relay.contains(&k1["wake"]));
    assert!(a.setup_script(ScriptKind::Pc, "root; id", "").is_err());
}

#[tokio::test]
async fn pausing_dns_hits_every_pihole_in_the_active_homelab_only() {
    let (a, store) = api();
    let s1 = serve_http(|r| if r.path == "/api/auth" && r.method == "POST" { Resp::ok(r#"{"session":{"sid":"S"}}"#) } else { Resp::ok("{}") }).await;
    let s2 = serve_http(|r| if r.path == "/api/auth" && r.method == "POST" { Resp::ok(r#"{"session":{"sid":"S"}}"#) } else { Resp::ok("{}") }).await;
    let other = serve_http(|_| Resp::ok("{}")).await;
    let lab2 = a.engine.db().put_homelab(&Homelab { name: "Cabin".into(), ..Homelab::default() }).unwrap();
    let mk = |name: &str, port: u16, lab: i64| Machine { connector: "PIHOLE".into(), connector_url: format!("http://127.0.0.1:{port}"), homelab_id: lab, ..mach(name) };
    for (n, p, l) in [("p1", s1.port, 1), ("p2", s2.port, 1), ("far", other.port, lab2)] {
        let id = a.put_machine(mk(n, p, l)).unwrap();
        store.put(&format!("svc_{id}"), b"pw").unwrap();
    }
    let r = a.pause_dns(Some(300)).await;
    assert_eq!(r, vec!["ok".to_string(), "ok".to_string()]);
    assert!(other.seen.lock().unwrap().is_empty());
}

#[test]
fn history_view_reports_uptime_and_incidents() {
    let (a, _) = api();
    let id = a.put_machine(mach("a")).unwrap();
    for (t, up) in [(100, true), (200, false), (300, true), (400, true)] { a.engine.db().insert_check(id, t, up).unwrap(); }
    let h = a.history(id, 0).unwrap();
    assert_eq!(h.uptime_pct, Some(75.0));
    assert_eq!(h.incidents.len(), 1);
    assert_eq!((h.incidents[0].start, h.incidents[0].end), (200, Some(300)));
}

#[test]
fn switching_the_active_homelab_changes_which_machines_are_listed() {
    let (a, _) = api();
    let lab2 = a.engine.db().put_homelab(&Homelab { name: "Cabin".into(), ..Homelab::default() }).unwrap();
    a.put_machine(mach("home")).unwrap();
    a.put_machine(Machine { homelab_id: lab2, ..mach("cabin") }).unwrap();
    assert_eq!(a.machines().unwrap().iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["home"]);
    a.set_active_lab(lab2).unwrap();
    assert_eq!(a.machines().unwrap().iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["cabin"]);
    assert!(a.set_active_lab(9999).is_err());
}

#[test]
fn a_locked_secret_store_blocks_tokens_and_keys_and_nothing_is_written_to_disk() {
    let engine = Arc::new(pulse_core::engine::Engine::new(Arc::new(Db::open_memory().unwrap()), Arc::new(MemoryStore::locked())));
    let a = Api::new(engine);
    let id = a.put_machine(Machine { connector: "JELLYFIN".into(), ..mach("jf") }).unwrap();
    assert!(a.set_token(id, Some("key")).is_err());
    assert!(a.public_keys().is_err());
    assert!(a.setup_script(ScriptKind::Pc, "pulsesleep", "").is_err());
    assert!(!a.has_token(id));
}
