//! Import of the phone's backup JSON (versions 1 and 2) and the desktop's own export, which uses the same format.
use crate::db::Db;
use crate::model::{Homelab, Machine};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ImportReport {
    pub machines: usize,
    pub homelabs: usize,
    /// Why each skipped entry was skipped.
    pub skipped: Vec<String>,
    /// Machines that already existed but now point at another host or service: their tokens and history no longer belong to them.
    pub reset_ids: Vec<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("not a valid backup file: {0}")]
    Parse(String),
    #[error("unsupported backup version {0}")]
    Version(i64),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
}

fn same_target(old: &Machine, new: &Machine) -> bool {
    old.host == new.host && old.alt_host == new.alt_host && old.connector == new.connector && old.connector_url == new.connector_url
}

/// Imports machines and homelabs; nothing is changed unless the whole file parses. A version 1 file has no labs: its machines go to `active_lab`.
pub fn import_phone_backup(json_text: &str, db: &Db, active_lab: i64) -> Result<ImportReport, BackupError> {
    let root: Value = serde_json::from_str(json_text).map_err(|e| BackupError::Parse(e.to_string()))?;
    let version = root.get("version").and_then(Value::as_i64).unwrap_or(1);
    if !(1..=2).contains(&version) { return Err(BackupError::Version(version)); }
    let servers = root.get("servers").and_then(Value::as_array).ok_or_else(|| BackupError::Parse("no servers list".into()))?;
    let labs_raw = root.get("labs").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut report = ImportReport::default();

    let mut labs = Vec::new();
    for (i, l) in labs_raw.iter().enumerate() {
        match serde_json::from_value::<Homelab>(l.clone()) {
            Ok(h) if h.id > 0 => labs.push(h),
            Ok(_) => report.skipped.push(format!("homelab #{}: no id", i + 1)),
            Err(e) => report.skipped.push(format!("homelab #{}: {e}", i + 1)),
        }
    }
    let mut machines = Vec::new();
    for (i, s) in servers.iter().enumerate() {
        match serde_json::from_value::<Machine>(s.clone()) {
            Ok(mut m) if m.id > 0 => {
                if labs_raw.is_empty() { m.homelab_id = active_lab; }
                machines.push(m);
            }
            Ok(m) => report.skipped.push(format!("machine {:?}: no id", m.name)),
            Err(e) => report.skipped.push(format!("machine #{}: {e}", i + 1)),
        }
    }

    // All or nothing: a database error half way rolls everything back.
    db.with(|c| c.execute_batch("BEGIN IMMEDIATE"))?;
    match apply(db, labs, machines, &mut report) {
        Ok(()) => db.with(|c| c.execute_batch("COMMIT"))?,
        Err(e) => {
            let _ = db.with(|c| c.execute_batch("ROLLBACK"));
            return Err(e.into());
        }
    }
    Ok(report)
}

fn apply(db: &Db, labs: Vec<Homelab>, machines: Vec<Machine>, report: &mut ImportReport) -> Result<(), rusqlite::Error> {
    let existing_labs: Vec<i64> = db.homelabs()?.iter().map(|h| h.id).collect();
    for h in &labs { db.put_homelab(h)?; report.homelabs += 1; }
    let known: Vec<i64> = existing_labs.into_iter().chain(labs.iter().map(|h| h.id)).collect();
    for m in machines {
        if !known.contains(&m.homelab_id) {
            report.skipped.push(format!("machine {:?}: unknown homelab {}", m.name, m.homelab_id));
            continue;
        }
        if let Some(old) = db.machine(m.id)? && !same_target(&old, &m) { report.reset_ids.push(m.id); }
        db.put_machine(&m)?;
        report.machines += 1;
    }
    Ok(())
}

/// The desktop's backup: same shape as the phone's version 2 (no secrets, keys or pins).
pub fn export(db: &Db) -> Result<String, BackupError> {
    let v = json!({ "version": 2, "settings": {}, "servers": db.all_machines()?, "labs": db.homelabs()? });
    serde_json::to_string_pretty(&v).map_err(|e| BackupError::Parse(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::model::{Homelab, Machine, MachineKind};

    const V2: &str = r#"{"version":2,"settings":{"title":"Homelab","appLock":true},"servers":[
        {"id":3,"name":"Atlas","host":"192.168.1.50","type":"DESKTOP","checkPort":22,"mac":"02:00:5E:10:20:8F","sshUser":"pulsesleep","homelabId":2,"extra":1},
        {"id":4,"name":"Pi","host":"192.168.1.9","type":"SOMETHING_NEW","checkPort":22,"homelabId":2}],
        "labs":[{"id":2,"name":"Cabin","relayHost":"192.168.1.2"}]}"#;
    const V1: &str = r#"{"version":1,"settings":{},"servers":[{"id":1,"name":"Old","host":"h","type":"PROXMOX","checkPort":8006}]}"#;

    #[test]
    fn imports_v2_with_labs_unknown_types_and_extra_fields() {
        let db = Db::open_memory().unwrap();
        let r = import_phone_backup(V2, &db, 1).unwrap();
        assert_eq!((r.machines, r.homelabs, r.skipped.len()), (2, 1, 0));
        assert_eq!(db.machines_in(2).unwrap().len(), 2);
        assert_eq!(db.machine(4).unwrap().unwrap().kind, MachineKind::Other);
        assert_eq!(db.homelabs().unwrap().iter().find(|h| h.id == 2).unwrap().relay_host, "192.168.1.2");
    }

    #[test]
    fn v1_machines_go_to_the_active_homelab() {
        let db = Db::open_memory().unwrap();
        let lab = db.put_homelab(&Homelab { name: "Active".into(), ..Homelab::default() }).unwrap();
        import_phone_backup(V1, &db, lab).unwrap();
        assert_eq!(db.machines_in(lab).unwrap()[0].name, "Old");
    }

    #[test]
    fn truncated_or_wrong_version_changes_nothing() {
        let db = Db::open_memory().unwrap();
        db.put_machine(&Machine { name: "Keep".into(), host: "h".into(), ..Machine::default() }).unwrap();
        assert!(import_phone_backup(&V2[..120], &db, 1).is_err());
        assert!(import_phone_backup(r#"{"version":9,"settings":{},"servers":[]}"#, &db, 1).is_err());
        assert_eq!(db.all_machines().unwrap().len(), 1);
    }

    #[test]
    fn one_bad_machine_is_reported_and_the_rest_import() {
        let db = Db::open_memory().unwrap();
        let json = r#"{"version":2,"settings":{},"servers":[{"id":1,"host":"no name"},{"id":2,"name":"Good","host":"h","type":"VM","checkPort":22}],"labs":[]}"#;
        let r = import_phone_backup(json, &db, 1).unwrap();
        assert_eq!((r.machines, r.skipped.len()), (1, 1));
        assert!(db.machine(2).unwrap().is_some());
    }

    #[test]
    fn export_then_import_round_trips() {
        let a = Db::open_memory().unwrap();
        import_phone_backup(V2, &a, 1).unwrap();
        let json = export(&a).unwrap();
        let b = Db::open_memory().unwrap();
        import_phone_backup(&json, &b, 1).unwrap();
        assert_eq!(a.all_machines().unwrap(), b.all_machines().unwrap());
    }
}
