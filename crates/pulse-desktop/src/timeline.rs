//! Turns history samples into fixed-width buckets for the uptime bar. Pure and tested.
use pulse_core::history::Check;

/// `n` equal buckets over `[since, now]`. Each is `Some(true)` when every sample in it was up, `Some(false)` when any was down, `None` without samples.
pub fn buckets(checks: &[Check], since: i64, now: i64, n: usize) -> Vec<Option<bool>> {
    let mut out = vec![None; n];
    if n == 0 || now <= since { return out; }
    let span = (now - since) as f64;
    for c in checks.iter().filter(|c| c.at >= since && c.at <= now) {
        let i = (((c.at - since) as f64 / span) * n as f64) as usize;
        let slot = &mut out[i.min(n - 1)];
        *slot = Some(slot.unwrap_or(true) && c.up);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(at: i64, up: bool) -> Check { Check { at, up } }

    #[test]
    fn samples_land_in_their_bucket_and_one_down_makes_the_bucket_down() {
        let b = buckets(&[c(5, true), c(15, true), c(16, false), c(95, true)], 0, 100, 10);
        assert_eq!(b[0], Some(true));
        assert_eq!(b[1], Some(false));
        assert_eq!(b[2], None);
        assert_eq!(b[9], Some(true));
    }

    #[test]
    fn samples_outside_the_window_are_ignored_and_the_end_belongs_to_the_last_bucket() {
        let b = buckets(&[c(-5, false), c(100, true), c(150, false)], 0, 100, 4);
        assert_eq!(b, vec![None, None, None, Some(true)]);
    }

    #[test]
    fn degenerate_inputs_give_empty_buckets_not_panics() {
        assert!(buckets(&[], 0, 100, 0).is_empty());
        assert_eq!(buckets(&[c(1, true)], 100, 100, 3), vec![None, None, None]);
    }
}
