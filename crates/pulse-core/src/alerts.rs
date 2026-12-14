//! The "machine down" rule, ported from the phone's `decideAlerts`.
use std::collections::{HashMap, HashSet};

pub const FAILS_BEFORE_ALERT: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry { pub id: i64, pub name: String, pub up: bool }

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AlertState {
    pub fails: HashMap<i64, u32>,
    pub sent: HashSet<i64>,
}

/// One round. A machine alerts after `FAILS_BEFORE_ALERT` failed rounds in a row, once per outage. With no network path (`path_ok` false)
/// nothing counts, so being away from home never raises an alert. While `silenced`, failures still count but nothing is marked sent,
/// so a machine still down when the silence ends alerts on the next round.
pub fn decide_alerts(entries: &[Entry], alerting: &HashSet<i64>, path_ok: bool, st: &mut AlertState, silenced: bool) -> Vec<Entry> {
    let mut notify = Vec::new();
    for e in entries.iter().filter(|e| alerting.contains(&e.id)) {
        if e.up {
            st.fails.insert(e.id, 0);
            st.sent.remove(&e.id);
            continue;
        }
        if !path_ok { continue; }
        let n = st.fails.get(&e.id).copied().unwrap_or(0) + 1;
        st.fails.insert(e.id, n);
        if n >= FAILS_BEFORE_ALERT && !silenced && st.sent.insert(e.id) { notify.push(e.clone()); }
    }
    notify
}

/// One notification per machine, or a single summary when several fail together (an upstream outage).
pub fn notification(down: &[Entry]) -> Option<(String, String)> {
    match down {
        [] => None,
        [one] => Some((format!("{} is down", one.name), format!("No answer on {FAILS_BEFORE_ALERT} checks in a row."))),
        many => Some((format!("{} machines are down", many.len()), many.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: i64, up: bool) -> Entry { Entry { id, name: format!("m{id}"), up } }

    #[test]
    fn alerts_after_two_failed_rounds_once_per_outage() {
        let mut st = AlertState::default();
        let alerting = [1].into();
        assert!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).is_empty());
        assert_eq!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).len(), 1);
        assert!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).is_empty(), "only once per outage");
    }

    #[test]
    fn coming_back_up_resets_so_the_next_outage_alerts_again() {
        let mut st = AlertState::default();
        let alerting = [1].into();
        for _ in 0..2 { decide_alerts(&[e(1, false)], &alerting, true, &mut st, false); }
        decide_alerts(&[e(1, true)], &alerting, true, &mut st, false);
        assert!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).is_empty());
        assert_eq!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).len(), 1);
    }

    #[test]
    fn no_network_path_counts_nothing() {
        let mut st = AlertState::default();
        let alerting = [1].into();
        for _ in 0..5 { assert!(decide_alerts(&[e(1, false)], &alerting, false, &mut st, false).is_empty()); }
        assert!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).is_empty(), "failures while pathless never counted");
    }

    #[test]
    fn silenced_failures_count_but_alert_when_silence_ends() {
        let mut st = AlertState::default();
        let alerting = [1].into();
        for _ in 0..3 { assert!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, true).is_empty()); }
        assert_eq!(decide_alerts(&[e(1, false)], &alerting, true, &mut st, false).len(), 1);
    }

    #[test]
    fn machines_not_marked_for_alerts_are_ignored() {
        let mut st = AlertState::default();
        for _ in 0..3 { assert!(decide_alerts(&[e(7, false)], &[1].into(), true, &mut st, false).is_empty()); }
    }

    #[test]
    fn several_down_at_once_give_one_batched_notification() {
        let (t, b) = notification(&[e(1, false), e(2, false)]).unwrap();
        assert_eq!((t.as_str(), b.as_str()), ("2 machines are down", "m1, m2"));
        let (t, b) = notification(&[e(1, false)]).unwrap();
        assert_eq!((t.as_str(), b.as_str()), ("m1 is down", "No answer on 2 checks in a row."));
        assert!(notification(&[]).is_none());
    }
}
