//! Builds the paste-in setup scripts from the templates in `assets/`. These run as root, so every value is checked first.
const SETUP_PC: &str = include_str!("../assets/setup-pc.sh");
const SETUP_RELAY: &str = include_str!("../assets/setup-relay.sh");
const SETUP_ACTIONS: &str = include_str!("../assets/setup-actions.sh");
const PULSE_STATS: &str = include_str!("../assets/pulse-stats.sh");
const PULSE_WAKE: &str = include_str!("../assets/pulse-wake.sh");
const PULSE_RUN: &str = include_str!("../assets/pulse-run.sh");

/// `^[a-z_][a-z0-9_-]{0,31}$`
pub fn valid_user(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 32 && (b[0].is_ascii_lowercase() || b[0] == b'_') && b[1..].iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// `^[A-Za-z0-9._-]{1,15}$`
pub fn valid_nic(s: &str) -> bool {
    (1..=15).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// `^ssh-ed25519 [A-Za-z0-9+/=]+ [a-z-]+$`
pub fn valid_key(s: &str) -> bool {
    let p: Vec<&str> = s.split(' ').collect();
    p.len() == 3 && p[0] == "ssh-ed25519" && !p[1].is_empty() && p[1].bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
        && !p[2].is_empty() && p[2].bytes().all(|c| c.is_ascii_lowercase() || c == b'-')
}

pub fn pc(user: &str, suspend_key: &str, stats_key: &str) -> Option<String> {
    if !valid_user(user) || !valid_key(suspend_key) || !valid_key(stats_key) { return None; }
    Some(SETUP_PC.replace("@STATS_SCRIPT@", PULSE_STATS.trim_end()).replace("@USER@", user).replace("@SUSPEND_KEY@", suspend_key).replace("@STATS_KEY@", stats_key))
}

pub fn relay(user: &str, nic: &str, wake_key: &str, stats_key: &str) -> Option<String> {
    if !valid_user(user) || !valid_nic(nic) || !valid_key(wake_key) || !valid_key(stats_key) { return None; }
    Some(SETUP_RELAY.replace("@WAKE_SCRIPT@", &PULSE_WAKE.trim_end().replace("@NIC@", nic)).replace("@STATS_SCRIPT@", PULSE_STATS.trim_end())
        .replace("@USER@", user).replace("@WAKE_KEY@", wake_key).replace("@STATS_KEY@", stats_key))
}

pub fn actions(user: &str, run_key: &str) -> Option<String> {
    if !valid_user(user) || !valid_key(run_key) { return None; }
    Some(SETUP_ACTIONS.replace("@RUN_SCRIPT@", PULSE_RUN.trim_end()).replace("@USER@", user).replace("@RUN_KEY@", run_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SK: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOsuspend homelab-pulse-desktop-suspend";
    const TK: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOstats homelab-pulse-desktop-stats";
    const WK: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOwake homelab-pulse-desktop-wake";
    const RK: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOrun homelab-pulse-desktop-actions";

    #[test]
    fn pc_script_embeds_user_keys_and_stats_script_with_no_placeholders_left() {
        let s = pc("pulsesleep", SK, TK).unwrap();
        assert!(s.contains(SK) && s.contains(TK) && s.contains("pulsesleep"));
        assert!(s.contains("cpu=$cpu $mem"), "pulse-stats embedded");
        assert!(!s.contains("@USER@") && !s.contains("@SUSPEND_KEY@") && !s.contains("@STATS_KEY@") && !s.contains("@STATS_SCRIPT@"));
    }

    #[test]
    fn relay_script_embeds_nic_and_wake_wrapper() {
        let s = relay("pulsewake", "vmbr0", WK, TK).unwrap();
        assert!(s.contains(WK) && s.contains("vmbr0") && !s.contains("@NIC@") && !s.contains("@WAKE_SCRIPT@"));
    }

    #[test]
    fn actions_script_embeds_runner_and_key() {
        let s = actions("pulsesleep", RK).unwrap();
        assert!(s.contains(RK) && s.contains("/etc/homelab-pulse/actions") && !s.contains("@RUN_SCRIPT@") && !s.contains("@RUN_KEY@"));
    }

    #[test]
    fn nothing_free_form_reaches_a_root_script() {
        assert!(pc("root; rm -rf /", SK, TK).is_none());
        assert!(pc("Pulse", SK, TK).is_none());
        assert!(pc("pulsesleep", "ssh-ed25519 AAAA x'; id; echo '", TK).is_none());
        assert!(pc("pulsesleep", "ssh-rsa AAAA c", TK).is_none());
        assert!(relay("pulsewake", "vmbr0;reboot", WK, TK).is_none());
        assert!(actions("a b", RK).is_none());
    }
}
