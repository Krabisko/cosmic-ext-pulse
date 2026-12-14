//! Uptime history: one sample per state change or every 5 minutes, kept 30 days.
use crate::db::{Db, Result};

pub const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// Polling is every 30 s; one row per 5 min (or per change) is plenty.
pub const MIN_GAP_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Check { pub at: i64, pub up: bool }

/// A stretch of down samples; `end` is None while the machine is still down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Incident { pub start: i64, pub end: Option<i64> }

/// Stores a sample when the state changed or `MIN_GAP_MS` passed. Returns whether it stored one.
pub fn record(db: &Db, machine: i64, up: bool, now: i64) -> Result<bool> {
    if let Some(last) = db.last_check(machine)? && last.up == up && now - last.at < MIN_GAP_MS { return Ok(false); }
    db.insert_check(machine, now, up)?;
    Ok(true)
}

/// Share of samples since `since` that were up, 0..=100; None when there are none.
pub fn uptime_pct(rows: &[Check], since: i64) -> Option<f64> {
    let r: Vec<&Check> = rows.iter().filter(|c| c.at >= since).collect();
    (!r.is_empty()).then(|| 100.0 * r.iter().filter(|c| c.up).count() as f64 / r.len() as f64)
}

/// `rows` oldest first. An incident starts at its first down sample and ends at the next up sample.
pub fn incidents(rows: &[Check]) -> Vec<Incident> {
    let (mut out, mut start) = (Vec::new(), None);
    for r in rows {
        match (r.up, start) {
            (false, None) => start = Some(r.at),
            (true, Some(s)) => { out.push(Incident { start: s, end: Some(r.at) }); start = None; }
            _ => {}
        }
    }
    if let Some(s) = start { out.push(Incident { start: s, end: None }); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn db() -> Db { Db::open_memory().unwrap() }
    fn mk(db: &Db, name: &str) -> i64 { db.put_machine(&crate::model::Machine { name: name.into(), host: "h".into(), ..Default::default() }).unwrap() }
    const MIN: i64 = 60_000;

    #[test]
    fn records_on_first_sample_on_change_and_every_five_minutes_only() {
        let db = db();
        let m = mk(&db, "a");
        assert!(record(&db, m, true, 0).unwrap());
        assert!(!record(&db, m, true, MIN).unwrap(), "same state within 5 min");
        assert!(record(&db, m, true, 5 * MIN).unwrap(), "5 min passed");
        assert!(record(&db, m, false, 5 * MIN + 1).unwrap(), "state change");
        assert_eq!(db.checks_since(m, 0).unwrap().len(), 3);
    }

    #[test]
    fn uptime_is_share_of_up_samples_in_the_window() {
        let rows = vec![Check { at: 10, up: true }, Check { at: 20, up: false }, Check { at: 30, up: true }, Check { at: 40, up: true }];
        assert_eq!(uptime_pct(&rows, 0), Some(75.0));
        assert_eq!(uptime_pct(&rows, 25), Some(100.0));
        assert_eq!(uptime_pct(&rows, 100), None);
    }

    #[test]
    fn incidents_start_at_first_down_and_end_at_next_up_and_can_be_open() {
        let r = |at, up| Check { at, up };
        let inc = incidents(&[r(1, true), r(2, false), r(3, false), r(4, true), r(5, false)]);
        assert_eq!(inc, vec![Incident { start: 2, end: Some(4) }, Incident { start: 5, end: None }]);
        assert!(incidents(&[]).is_empty());
    }

    #[test]
    fn prune_drops_samples_older_than_thirty_days_and_delete_for_clears_one_machine() {
        let db = db();
        let day = 24 * 3600 * 1000i64;
        let (a, b) = (mk(&db, "a"), mk(&db, "b"));
        record(&db, a, true, 0).unwrap();
        record(&db, a, false, 31 * day).unwrap();
        record(&db, b, true, 31 * day).unwrap();
        db.prune_checks(31 * day - KEEP_MS).unwrap();
        assert_eq!(db.checks_since(a, 0).unwrap().len(), 1);
        db.delete_checks_for(a).unwrap();
        assert!(db.checks_since(a, 0).unwrap().is_empty());
        assert_eq!(db.checks_since(b, 0).unwrap().len(), 1);
    }

    #[test]
    fn deleting_a_machine_removes_its_history() {
        let db = db();
        let id = db.put_machine(&crate::model::Machine { name: "a".into(), host: "h".into(), ..Default::default() }).unwrap();
        record(&db, id, true, 0).unwrap();
        db.delete_machine(id).unwrap();
        assert!(db.checks_since(id, 0).unwrap().is_empty());
    }
}
