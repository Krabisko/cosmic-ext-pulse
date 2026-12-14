mod common;
use common::{Sshd, sshd_available};
use pulse_core::db::Db;
use pulse_core::engine::{Engine, EngineError};
use pulse_core::model::{Homelab, Machine, MachineKind};
use pulse_core::secrets::{MemoryStore, SecretStore};
use pulse_core::ssh::keys::{KeyRole, public_line};
use std::sync::Arc;

const MAC: &str = "02:00:5E:10:20:8F";
const STATS: &str = "printf 'cpu=5.0 mem_used=1000 mem_total=2000 temp=40 rx=10 tx=20\\nspecs=Test CPU · 4 threads\\n'";

fn authorized(store: &dyn SecretStore) -> String {
    let line = |role, cmd: &str| format!("restrict,command=\"{cmd}\" {}\n", public_line(store, role).unwrap());
    line(KeyRole::Stats, STATS) + &line(KeyRole::Suspend, "true") + &line(KeyRole::Wake, "echo pulse-wake ok \\\"$SSH_ORIGINAL_COMMAND\\\"") + &line(KeyRole::Actions, "echo run:$SSH_ORIGINAL_COMMAND; echo pulse-exit=0")
}

struct Rig { engine: Engine, db: Arc<Db>, sshd: Sshd }

fn rig(name: &str) -> Option<Rig> {
    if !sshd_available() { return None; }
    let store: Arc<MemoryStore> = Arc::new(MemoryStore::default());
    let sshd = Sshd::start(name, &authorized(&*store));
    let db = Arc::new(Db::open_memory().unwrap());
    let engine = Engine::new(db.clone(), store);
    Some(Rig { engine, db, sshd })
}

fn machine(rig: &Rig, name: &str) -> Machine {
    Machine { name: name.into(), host: "127.0.0.1".into(), kind: MachineKind::Desktop, check_port: rig.sshd.port, ssh_port: rig.sshd.port, ssh_user: Sshd::user(), mac: MAC.into(), ..Machine::default() }
}

#[tokio::test]
async fn a_reachable_machine_is_up_with_stats_and_its_history_is_recorded_once() {
    let Some(r) = rig("eng1") else { return };
    r.db.put_machine(&machine(&r, "Atlas")).unwrap();
    let round = r.engine.run_round(1_000).await;
    let s = &round.statuses[0];
    assert!(s.up);
    let st = s.stats.as_ref().expect("stats over the forced command");
    assert_eq!((st.cpu_pct, st.temp_c, st.specs.as_deref()), (5.0, Some(40), Some("Test CPU · 4 threads")));
    assert_eq!(r.db.checks_since(s.id, 0).unwrap().len(), 1);
    r.engine.run_round(2_000).await;
    assert_eq!(r.db.checks_since(s.id, 0).unwrap().len(), 1, "same state within 5 minutes adds nothing");
}

#[tokio::test]
async fn a_dead_machine_is_down_and_alerts_after_two_rounds_only_when_something_else_is_up() {
    let Some(r) = rig("eng2") else { return };
    r.db.put_machine(&machine(&r, "Up")).unwrap();
    let mut dead = machine(&r, "Dead");
    dead.host = "192.0.2.55".into();
    dead.check_port = 9;
    dead.alert = true;
    dead.ssh_user = String::new();
    r.db.put_machine(&dead).unwrap();
    let r1 = r.engine.run_round(1).await;
    assert!(!r1.statuses.iter().find(|s| s.name == "Dead").unwrap().up);
    assert!(r1.notify.is_empty());
    let r2 = r.engine.run_round(2).await;
    assert_eq!(r2.notify.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["Dead"]);
    assert!(r.engine.run_round(3).await.notify.is_empty(), "once per outage");
}

#[tokio::test]
async fn nothing_answering_means_the_path_is_broken_not_the_machines_so_no_alert_and_no_history() {
    let Some(r) = rig("eng3") else { return };
    let mut dead = machine(&r, "Dead");
    dead.host = "192.0.2.55".into();
    dead.check_port = 9;
    dead.alert = true;
    dead.ssh_user = String::new();
    let id = r.db.put_machine(&dead).unwrap();
    for t in 1..=4 { assert!(r.engine.run_round(t).await.notify.is_empty()); }
    assert!(r.db.checks_since(id, 0).unwrap().is_empty());
}

#[tokio::test]
async fn silence_holds_alerts_back_until_it_ends() {
    let Some(r) = rig("eng4") else { return };
    r.db.put_machine(&machine(&r, "Up")).unwrap();
    let mut dead = machine(&r, "Dead");
    dead.host = "192.0.2.55".into();
    dead.check_port = 9;
    dead.alert = true;
    dead.ssh_user = String::new();
    r.db.put_machine(&dead).unwrap();
    r.engine.silence_until(10_000);
    for t in [1, 2, 3] { assert!(r.engine.run_round(t).await.notify.is_empty()); }
    assert_eq!(r.engine.run_round(10_001).await.notify.len(), 1);
}

#[tokio::test]
async fn suspend_uses_the_suspend_key_and_needs_a_mac_and_user() {
    let Some(r) = rig("eng5") else { return };
    let id = r.db.put_machine(&machine(&r, "Atlas")).unwrap();
    r.engine.suspend(id).await.unwrap();
    let mut no_user = machine(&r, "NoUser");
    no_user.ssh_user = String::new();
    let id2 = r.db.put_machine(&no_user).unwrap();
    assert!(matches!(r.engine.suspend(id2).await, Err(EngineError::Unsupported(_))));
    assert!(matches!(r.engine.suspend(9999).await, Err(EngineError::NoSuchMachine)));
}

#[tokio::test]
async fn wake_through_the_relay_sends_exactly_the_mac_and_requires_the_ok_reply() {
    let Some(r) = rig("eng6") else { return };
    let lab = Homelab { id: 1, name: "Homelab".into(), relay_host: "127.0.0.1".into(), relay_port: r.sshd.port, relay_user: Sshd::user(), wake_method: "PROXMOX_SSH".into(), ..Homelab::default() };
    r.db.put_homelab(&lab).unwrap();
    let id = r.db.put_machine(&machine(&r, "Atlas")).unwrap();
    assert_eq!(r.engine.wake(id).await.unwrap(), format!("Wake packet sent through the relay to Atlas ({MAC})"));
    let mut bad = machine(&r, "Bad");
    bad.mac = "02:00:5E:10:20:8F;reboot".into();
    let id2 = r.db.put_machine(&bad).unwrap();
    assert!(matches!(r.engine.wake(id2).await, Err(EngineError::BadMac)));
}

#[tokio::test]
async fn an_old_relay_that_does_not_echo_ok_is_reported_outdated() {
    if !sshd_available() { return; }
    let store: Arc<MemoryStore> = Arc::new(MemoryStore::default());
    let ak = format!("restrict,command=\"true\" {}\n", public_line(&*store, KeyRole::Wake).unwrap());
    let sshd = Sshd::start("eng7", &ak);
    let db = Arc::new(Db::open_memory().unwrap());
    db.put_homelab(&Homelab { id: 1, name: "H".into(), relay_host: "127.0.0.1".into(), relay_port: sshd.port, relay_user: Sshd::user(), wake_method: "PROXMOX_SSH".into(), ..Homelab::default() }).unwrap();
    let id = db.put_machine(&Machine { name: "A".into(), host: "h".into(), mac: MAC.into(), ..Machine::default() }).unwrap();
    let r = Engine::new(db, store).wake(id).await;
    assert!(matches!(r, Err(EngineError::RelayOutdated)), "{r:?}");
}

#[tokio::test]
async fn actions_list_and_run_go_through_the_actions_key_with_validated_names() {
    let Some(r) = rig("eng8") else { return };
    let id = r.db.put_machine(&Machine { actions: true, ..machine(&r, "Atlas") }).unwrap();
    let res = r.engine.run_action(id, "uptime").await.unwrap();
    assert_eq!((res.output.as_str(), res.exit), ("run:run uptime", Some(0)));
    assert!(matches!(r.engine.run_action(id, "../etc/passwd").await, Err(EngineError::Action(_))));
}

#[test]
fn same_subnet_compares_ipv4_with_the_prefix() {
    use pulse_core::engine::same_subnet;
    use std::net::Ipv4Addr;
    let local = (Ipv4Addr::new(192, 168, 1, 50), 24);
    assert!(same_subnet(local, "192.168.1.3"));
    assert!(!same_subnet(local, "192.168.2.3"));
    assert!(!same_subnet(local, "not-an-ip"));
    assert!(!same_subnet(local, "10.8.0.2"));
}

mod caching {
    use super::*;
    use pulse_core::secrets::SecretError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts reads of the secret store, to prove the daemon does not hit the Secret Service on every round.
    struct Counting { inner: MemoryStore, gets: AtomicUsize, locked: bool }
    impl Counting {
        fn new(locked: bool) -> Arc<Self> { Arc::new(Counting { inner: MemoryStore::default(), gets: AtomicUsize::new(0), locked }) }
        fn gets(&self) -> usize { self.gets.load(Ordering::SeqCst) }
    }
    impl SecretStore for Counting {
        fn get(&self, n: &str) -> Result<Option<Vec<u8>>, SecretError> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if self.locked { Err(SecretError::Locked) } else { self.inner.get(n) }
        }
        fn put(&self, n: &str, v: &[u8]) -> Result<(), SecretError> { if self.locked { Err(SecretError::Locked) } else { self.inner.put(n, v) } }
        fn delete(&self, n: &str) -> Result<(), SecretError> { self.inner.delete(n) }
    }

    #[tokio::test]
    async fn keys_are_read_from_the_secret_store_once_not_every_round() {
        if !sshd_available() { return; }
        let store = Counting::new(false);
        let sshd = Sshd::start("cache1", &authorized(&*store));
        store.gets.store(0, Ordering::SeqCst);
        let db = Arc::new(Db::open_memory().unwrap());
        let engine = Engine::new(db.clone(), store.clone());
        for name in ["a", "b"] {
            db.put_machine(&Machine { name: name.into(), host: "127.0.0.1".into(), check_port: sshd.port, ssh_port: sshd.port, ssh_user: Sshd::user(), ..Machine::default() }).unwrap();
        }
        for t in 1..=3 { engine.run_round(t * 1000).await; }
        assert_eq!(store.gets(), 1, "one read of the stats key for 3 rounds and 2 machines");
    }

    #[tokio::test]
    async fn a_locked_secret_store_is_not_retried_every_round() {
        let store = Counting::new(true);
        let db = Arc::new(Db::open_memory().unwrap());
        let engine = Engine::new(db.clone(), store.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        db.put_machine(&Machine { name: "a".into(), host: "127.0.0.1".into(), check_port: l.local_addr().unwrap().port(), ssh_user: "x".into(), ..Machine::default() }).unwrap();
        for t in 1..=4 { engine.run_round(t * 1000).await; }
        assert_eq!(store.gets(), 1, "after the first Locked answer the engine waits before asking again");
    }

    #[tokio::test]
    async fn a_new_key_is_picked_up_after_regenerating() {
        let store = Counting::new(false);
        let engine = Engine::new(Arc::new(Db::open_memory().unwrap()), store.clone());
        let a = engine.key(KeyRole::Stats).unwrap();
        assert_eq!(a, engine.key(KeyRole::Stats).unwrap());
        pulse_core::ssh::keys::regenerate(&*store, KeyRole::Stats).unwrap();
        engine.forget_keys();
        assert_ne!(a, engine.key(KeyRole::Stats).unwrap());
    }
}

#[tokio::test]
async fn alert_state_survives_a_daemon_restart_so_a_machine_already_down_does_not_alert_again() {
    let Some(r) = rig("eng9") else { return };
    r.db.put_machine(&machine(&r, "Up")).unwrap();
    let mut dead = machine(&r, "Dead");
    dead.host = "192.0.2.55".into();
    dead.check_port = 9;
    dead.alert = true;
    dead.ssh_user = String::new();
    r.db.put_machine(&dead).unwrap();
    r.engine.run_round(1).await;
    assert_eq!(r.engine.run_round(2).await.notify.len(), 1);
    let again = Engine::new(r.db.clone(), Arc::new(MemoryStore::default()));
    assert!(again.run_round(3).await.notify.is_empty(), "already alerted before the restart");
}
