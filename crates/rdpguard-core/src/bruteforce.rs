//! Brute-force detection: failed logons (Security log, event 4625) counted per source IP.
//! OWNER: bruteforce agent. Contract below must keep its signatures.

use crate::model::BruteForceSettings;
use anyhow::Result;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq)]
pub struct FailedLogon {
    pub record_id: u64,
    pub time: DateTime<Utc>,
    pub ip: String,
    pub user: String,
}

/// Record id of the newest Security-log event (0 if none) — the scan starts from "now".
pub fn latest_record_id() -> Result<u64> {
    todo!()
}

/// 4625 events with record id > `last`, oldest first, only those with a real source IPv4.
pub fn read_failed_logons_since(_last: u64) -> Result<Vec<FailedLogon>> {
    todo!()
}

/// Make sure "Audit Logon: Failure" is on, otherwise 4625 is never written.
pub fn ensure_failure_auditing() -> Result<()> {
    todo!()
}

/// Sliding-window failure counter per IP.
#[derive(Debug, Default)]
pub struct Tracker {}

impl Tracker {
    /// Record one failure. Returns Some(count) when the IP reaches the threshold inside the window
    /// (and forgets that IP's history), else None.
    pub fn record(&mut self, _ip: &str, _time: DateTime<Utc>, _cfg: &BruteForceSettings) -> Option<u32> {
        todo!()
    }
}
