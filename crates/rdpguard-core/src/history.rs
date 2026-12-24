//! Past RDP connections, read from the log Windows keeps itself (LocalSessionManager/Operational),
//! so nothing is stored here and connections from before RdpGuard was installed show up too.

use crate::bruteforce::{element_text, next_batch, query, render_xml, time_created, unescape};
use crate::model::{Connection, SessionInfo};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::net::IpAddr;
use windows::core::w;
use windows::Win32::System::EventLog::EvtQueryReverseDirection;

/// 21 signed in, 23 signed out, 24 disconnected, 25 reconnected.
const XPATH: &str = "*[System[(EventID=21 or EventID=23 or EventID=24 or EventID=25)]]";
/// ponytail: Windows' default 1 MB log holds about 1500 events; the cap only matters if it was enlarged.
const MAX_EVENTS: usize = 3000;
const MAX_ROWS: usize = 200;

#[derive(Debug, Clone)]
struct Event {
    id: u32,
    time: DateTime<Utc>,
    session: u32,
    user: String,
    /// None for the computer's own screen ("LOCAL", translated on some Windows languages).
    address: Option<String>,
}

fn parse(xml: &str) -> Option<Event> {
    let address = element_text(xml, "Address").and_then(|a| {
        let bare = a.split('%').next().unwrap_or(a);
        bare.parse::<IpAddr>().ok().map(|ip| ip.to_canonical().to_string())
    });
    Some(Event {
        id: element_text(xml, "EventID")?.parse().ok()?,
        time: time_created(xml)?,
        session: element_text(xml, "SessionID")?.parse().ok()?,
        user: unescape(element_text(xml, "User").unwrap_or_default()),
        address,
    })
}

/// Pair starts with ends. `events` run oldest first; the result newest first.
fn connections(events: &[Event], now: &[SessionInfo]) -> Vec<Connection> {
    let mut out: Vec<Connection> = Vec::new();
    // Session id → its connection that has not ended yet.
    let mut open: HashMap<u32, usize> = HashMap::new();
    for e in events {
        match e.id {
            21 | 25 => {
                // Still open here means the end was never logged (power loss): it stays unknown.
                open.remove(&e.session);
                if let Some(address) = &e.address {
                    open.insert(e.session, out.len());
                    out.push(Connection { user: e.user.clone(), address: address.clone(), start: e.time, end: None, signed_out: false, active: false });
                }
            }
            _ => {
                if let Some(i) = open.remove(&e.session) {
                    out[i].end = Some(e.time);
                    out[i].signed_out = e.id == 23;
                }
            }
        }
    }
    for (session, i) in open {
        let name = out[i].user.rsplit('\\').next().unwrap_or_default().to_lowercase();
        out[i].active = now.iter().any(|s| s.id == session && s.state == "Active" && !s.client_address.is_empty() && s.user.to_lowercase() == name);
    }
    out.reverse();
    out.truncate(MAX_ROWS);
    out
}

pub fn list() -> Result<Vec<Connection>> {
    let results = query(w!("Microsoft-Windows-TerminalServices-LocalSessionManager/Operational"), XPATH, EvtQueryReverseDirection.0)?;
    let mut events = Vec::new();
    while events.len() < MAX_EVENTS {
        let batch = next_batch(&results, 64)?;
        if batch.is_empty() {
            break;
        }
        for e in &batch {
            events.extend(parse(&render_xml(e)?));
        }
    }
    events.reverse();
    Ok(connections(&events, &crate::sessions::list().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: u32, min: i64, session: u32, address: &str) -> Event {
        let xml = format!(
            "<Event><System><EventID>{id}</EventID><TimeCreated SystemTime='2026-12-20T10:{min:02}:00.0Z'/></System><UserData><EventXML xmlns='Event_NS'><User>PC\\dana</User><SessionID>{session}</SessionID><Address>{address}</Address></EventXML></UserData></Event>"
        );
        parse(&xml).expect("parsed")
    }

    #[test]
    fn pairs_starts_with_ends() {
        let c = connections(
            &[
                ev(21, 0, 1, "LOCAL"),
                ev(21, 1, 2, "203.0.113.7"),
                ev(24, 5, 2, "203.0.113.7"),
                ev(25, 10, 2, "198.51.100.9"),
                // Windows logs the sign-out before the disconnect that follows it.
                ev(23, 20, 2, ""),
                ev(24, 20, 2, "198.51.100.9"),
            ],
            &[],
        );
        assert_eq!(c.len(), 2, "the computer's own screen is not a connection");
        assert_eq!((c[0].address.as_str(), c[0].signed_out), ("198.51.100.9", true));
        assert_eq!((c[0].end.expect("ended") - c[0].start).num_minutes(), 10);
        assert_eq!((c[1].address.as_str(), c[1].signed_out), ("203.0.113.7", false));
    }

    #[test]
    fn open_ones_are_active_only_when_the_session_is() {
        let events = [ev(21, 1, 2, "203.0.113.7"), ev(21, 30, 2, "::ffff:198.51.100.9")];
        let s = SessionInfo { id: 2, user: "Dana".into(), state: "Active".into(), client_address: "198.51.100.9".into(), ..Default::default() };
        let c = connections(&events, &[s]);
        assert!(c[0].active && c[0].address == "198.51.100.9");
        assert!(!c[1].active && c[1].end.is_none(), "a lost end stays unknown");
        assert!(!connections(&events, &[])[0].active);
    }

    #[test]
    fn reading_the_log_does_not_panic() {
        let _ = list();
    }
}
