//! SSH host keys, trust on first use. Pins are keyed by "host:port" and hold the key's SHA256 fingerprint.
use crate::db::Db;

#[derive(Debug, PartialEq, Eq)]
pub enum PinCheck { NewlyTrusted, Match, Changed }

const KIND: &str = "ssh";

pub fn check_pin(db: &Db, host_port: &str, fingerprint: &str) -> PinCheck {
    match db.pin_get(KIND, host_port).ok().flatten() {
        None => {
            let _ = db.pin_put(KIND, host_port, fingerprint);
            PinCheck::NewlyTrusted
        }
        Some(p) if p == fingerprint => PinCheck::Match,
        Some(_) => PinCheck::Changed,
    }
}

pub fn reset_pin(db: &Db, host_port: &str) {
    let _ = db.pin_delete(KIND, host_port);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn first_sight_is_trusted_and_remembered_then_same_key_passes() {
        let db = Db::open_memory().unwrap();
        assert_eq!(check_pin(&db, "h:22", "SHA256:aaa"), PinCheck::NewlyTrusted);
        assert_eq!(check_pin(&db, "h:22", "SHA256:aaa"), PinCheck::Match);
    }

    #[test]
    fn a_different_key_is_refused_and_not_stored() {
        let db = Db::open_memory().unwrap();
        check_pin(&db, "h:22", "SHA256:aaa");
        assert_eq!(check_pin(&db, "h:22", "SHA256:bbb"), PinCheck::Changed);
        assert_eq!(check_pin(&db, "h:22", "SHA256:aaa"), PinCheck::Match);
    }

    #[test]
    fn reset_forgets_the_pin() {
        let db = Db::open_memory().unwrap();
        check_pin(&db, "h:22", "SHA256:aaa");
        reset_pin(&db, "h:22");
        assert_eq!(check_pin(&db, "h:22", "SHA256:bbb"), PinCheck::NewlyTrusted);
    }
}
