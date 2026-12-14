use pulse_core::db::Db;
use pulse_core::model::{Homelab, Machine, MachineKind};

fn machine(name: &str, lab: i64) -> Machine {
    Machine { name: name.into(), host: "192.168.1.50".into(), kind: MachineKind::Desktop, check_port: 22, homelab_id: lab, ..Machine::default() }
}

#[test]
fn migrate_empty_db_creates_default_homelab_one() {
    let db = Db::open_memory().unwrap();
    let labs = db.homelabs().unwrap();
    assert_eq!(labs.len(), 1);
    assert_eq!((labs[0].id, labs[0].name.as_str()), (1, "Homelab"));
    assert_eq!((labs[0].wol_port, labs[0].relay_user.as_str(), labs[0].relay_nic.as_str()), (9, "pulsewake", "vmbr0"));
}

#[test]
fn machine_round_trips_and_gets_an_id() {
    let db = Db::open_memory().unwrap();
    let mut m = machine("Atlas", 1);
    m.mac = "02:00:5E:10:20:8F".into();
    m.ssh_user = "pulsesleep".into();
    let id = db.put_machine(&m).unwrap();
    assert!(id > 0);
    let got = db.machine(id).unwrap().unwrap();
    assert_eq!(got.name, "Atlas");
    assert_eq!(got.id, id);
    assert_eq!(got.mac, "02:00:5E:10:20:8F");
    assert_eq!(got.ssh_port, 22);
}

#[test]
fn put_machine_with_existing_id_updates() {
    let db = Db::open_memory().unwrap();
    let id = db.put_machine(&machine("A", 1)).unwrap();
    let mut m = db.machine(id).unwrap().unwrap();
    m.name = "B".into();
    assert_eq!(db.put_machine(&m).unwrap(), id);
    assert_eq!(db.machines_in(1).unwrap().len(), 1);
    assert_eq!(db.machine(id).unwrap().unwrap().name, "B");
}

#[test]
fn delete_machine_removes_it() {
    let db = Db::open_memory().unwrap();
    let id = db.put_machine(&machine("A", 1)).unwrap();
    db.delete_machine(id).unwrap();
    assert!(db.machine(id).unwrap().is_none());
}

#[test]
fn deleting_a_homelab_deletes_its_machines_but_not_others() {
    let db = Db::open_memory().unwrap();
    let lab2 = db.put_homelab(&Homelab { name: "Cabin".into(), ..Homelab::default() }).unwrap();
    let a = db.put_machine(&machine("A", 1)).unwrap();
    let b = db.put_machine(&machine("B", lab2)).unwrap();
    db.delete_homelab(lab2).unwrap();
    assert!(db.machine(b).unwrap().is_none());
    assert!(db.machine(a).unwrap().is_some());
    assert_eq!(db.homelabs().unwrap().len(), 1);
}

#[test]
fn machines_in_orders_by_sort_order_then_name() {
    let db = Db::open_memory().unwrap();
    let mut z = machine("Z", 1); z.sort_order = 0;
    let mut a = machine("A", 1); a.sort_order = 1;
    let mut b = machine("B", 1); b.sort_order = 0;
    for m in [&z, &a, &b] { db.put_machine(m).unwrap(); }
    let names: Vec<_> = db.machines_in(1).unwrap().into_iter().map(|m| m.name).collect();
    assert_eq!(names, ["B", "Z", "A"]);
}

#[test]
fn migrate_is_idempotent_on_a_file_db() {
    let dir = std::env::temp_dir().join(format!("pulse-db-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.db");
    { let db = Db::open(&path).unwrap(); db.put_machine(&machine("Keep", 1)).unwrap(); }
    let db = Db::open(&path).unwrap();
    assert_eq!(db.machines_in(1).unwrap()[0].name, "Keep");
    std::fs::remove_dir_all(&dir).ok();
}
