//! Types shared between the daemon and its clients (app and applet), sent as JSON over D-Bus.
use crate::stats::Stats;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MachineStatus {
    pub id: i64,
    pub name: String,
    pub up: bool,
    pub latency_ms: Option<u64>,
    /// "ping" or "tcp"
    pub method: Option<String>,
    pub stats: Option<Stats>,
    /// One line from the machine's service connector, if it has one.
    pub service: Option<String>,
    /// True when the away address answered instead of the home address.
    pub via_away: bool,
    pub checked_at: i64,
    pub error: Option<String>,
}
