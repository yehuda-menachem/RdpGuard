//! Brute-force detection: failed logons (Security log, event 4625) counted per source IP.
//! OWNER: bruteforce agent. Contract below must keep its signatures.

use crate::model::BruteForceSettings;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS};
use windows::Win32::System::EventLog::{
    EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryForwardDirection, EvtQueryReverseDirection, EvtRender,
    EvtRenderEventXml, EVT_HANDLE,
};

#[derive(Debug, Clone, PartialEq)]
pub struct FailedLogon {
    pub record_id: u64,
    pub time: DateTime<Utc>,
    /// `validate::ban_target` form: an IPv4 address or an IPv6 /64.
    pub ip: String,
    pub user: String,
}

/// Logon subcategory GUID — locale independent, unlike "Logon"/"כניסה".
const LOGON_SUBCATEGORY: &str = "{0CCE9215-69AE-11D9-BED3-505054503030}";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BATCH: usize = 64;
const NEXT_TIMEOUT_MS: u32 = 5_000;

// ---------------------------------------------------------------------------------------------
// EvtQuery plumbing
// ---------------------------------------------------------------------------------------------

/// Owns an EVT_HANDLE and closes it on drop.
pub(crate) struct EvtHandle(EVT_HANDLE);

impl Drop for EvtHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the handle came from EvtQuery/EvtNext and is closed exactly once here.
            let _ = unsafe { EvtClose(self.0) };
        }
    }
}

pub(crate) fn query(channel: PCWSTR, xpath: &str, direction: u32) -> Result<EvtHandle> {
    let xpath = HSTRING::from(xpath);
    // SAFETY: path and query are valid NUL-terminated wide strings that outlive the call.
    let h = unsafe { EvtQuery(None, channel, &xpath, EvtQueryChannelPath.0 | direction) }
        .context("EvtQuery failed (reading this event log requires administrator/SYSTEM)")?;
    Ok(EvtHandle(h))
}

/// Next batch of events; empty when the result set is exhausted.
pub(crate) fn next_batch(results: &EvtHandle, max: usize) -> Result<Vec<EvtHandle>> {
    let mut raw = vec![0isize; max];
    let mut returned = 0u32;
    // SAFETY: `raw` is a writable buffer of `max` handles; `returned` is a live local.
    match unsafe { EvtNext(results.0, &mut raw, NEXT_TIMEOUT_MS, 0, &mut returned) } {
        Ok(()) => {
            let n = (returned as usize).min(max);
            Ok(raw[..n].iter().map(|&h| EvtHandle(EVT_HANDLE(h))).collect())
        }
        Err(e) if e.code() == ERROR_NO_MORE_ITEMS.into() => Ok(Vec::new()),
        Err(e) => Err(e).context("EvtNext failed"),
    }
}

pub(crate) fn render_xml(event: &EvtHandle) -> Result<String> {
    let mut used = 0u32;
    let mut props = 0u32;
    // SAFETY: size probe — zero-length buffer, out-params are live locals.
    match unsafe { EvtRender(None, event.0, EvtRenderEventXml.0, 0, None, &mut used, &mut props) } {
        Ok(()) => return Ok(String::new()),
        Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.into() => {}
        Err(e) => return Err(e).context("EvtRender (size probe) failed"),
    }
    let mut buf = vec![0u16; (used as usize).div_ceil(2)];
    let bytes = u32::try_from(buf.len() * 2).context("event XML too large")?;
    // SAFETY: `buf` is writable for `bytes` bytes; out-params are live locals.
    unsafe { EvtRender(None, event.0, EvtRenderEventXml.0, bytes, Some(buf.as_mut_ptr().cast()), &mut used, &mut props) }
        .context("EvtRender failed")?;
    let chars = (used as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..chars]);
    Ok(s.trim_end_matches('\0').to_string())
}

// ---------------------------------------------------------------------------------------------
// XML extraction (pure)
// ---------------------------------------------------------------------------------------------

/// Text of the first `<tag>…</tag>` element (no attributes on the tag).
pub(crate) fn element_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find("</")? + start;
    Some(xml[start..end].trim())
}

fn record_id(xml: &str) -> Option<u64> {
    element_text(xml, "EventRecordID")?.parse().ok()
}

/// Value of `attr='…'` or `attr="…"` within `s`.
fn attr_value<'a>(s: &'a str, attr: &str) -> Option<&'a str> {
    let key = format!("{attr}=");
    let pos = s.find(&key)? + key.len();
    let rest = &s[pos..];
    let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let rest = &rest[1..];
    Some(&rest[..rest.find(quote)?])
}

pub(crate) fn time_created(xml: &str) -> Option<DateTime<Utc>> {
    let start = xml.find("<TimeCreated")?;
    let tag = &xml[start..start + xml[start..].find('>')?];
    let v = attr_value(tag, "SystemTime")?;
    DateTime::parse_from_rfc3339(v).ok().map(|t| t.with_timezone(&Utc))
}

/// Text of `<Data Name='name'>…</Data>` (either quote style). Self-closing → empty string.
fn data_value(xml: &str, name: &str) -> Option<String> {
    let pos = [format!("Name='{name}'"), format!("Name=\"{name}\"")].iter().find_map(|k| xml.find(k.as_str()))?;
    let after = &xml[pos..];
    let gt = after.find('>')?;
    if after[..gt].ends_with('/') {
        return Some(String::new());
    }
    let body = &after[gt + 1..];
    let end = body.find('<')?;
    Some(unescape(body[..end].trim()))
}

pub(crate) fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Parse one 4625 event XML. None when the record id is missing or there is no source address.
fn parse_failed_logon(xml: &str) -> Option<FailedLogon> {
    let record_id = record_id(xml)?;
    let ip = crate::validate::ban_target(&data_value(xml, "IpAddress")?)?;
    let time = time_created(xml).unwrap_or_else(|| {
        crate::warn!("4625 record {record_id}: unreadable TimeCreated, using now");
        Utc::now()
    });
    let user = data_value(xml, "TargetUserName").unwrap_or_default();
    Some(FailedLogon { record_id, time, ip, user })
}

// ---------------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------------

/// Record id of the newest Security-log event (0 if none) — the scan starts from "now".
pub fn latest_record_id() -> Result<u64> {
    let results = query(w!("Security"), "*", EvtQueryReverseDirection.0)?;
    let Some(event) = next_batch(&results, 1)?.into_iter().next() else { return Ok(0) };
    let xml = render_xml(&event)?;
    record_id(&xml).context("newest Security event has no EventRecordID")
}

/// 4625 events with record id > `last`, oldest first, only those with a source address. Also returns
/// the newest record id seen, so events without an address are not read again on every scan.
pub fn read_failed_logons_since(last: u64) -> Result<(Vec<FailedLogon>, u64)> {
    let xpath = format!("*[System[(EventID=4625) and (EventRecordID>{last})]]");
    let results = query(w!("Security"), &xpath, EvtQueryForwardDirection.0)?;
    let mut out = Vec::new();
    let mut newest = last;
    loop {
        let batch = next_batch(&results, BATCH)?;
        if batch.is_empty() {
            break;
        }
        for event in &batch {
            match render_xml(event) {
                Ok(xml) => {
                    newest = newest.max(record_id(&xml).unwrap_or(0));
                    out.extend(parse_failed_logon(&xml));
                }
                Err(e) => crate::warn!("skipping unreadable 4625 event: {e:#}"),
            }
        }
    }
    Ok((out, newest))
}

/// Make sure "Audit Logon: Failure" is on, otherwise 4625 is never written.
pub fn ensure_failure_auditing() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::var_os("SystemRoot")
        .map(|root| std::path::PathBuf::from(root).join("System32").join("auditpol.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "auditpol.exe".into());
    let out = std::process::Command::new(&exe)
        .args(["/set", &format!("/subcategory:{LOGON_SUBCATEGORY}"), "/failure:enable"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("failed to run {}", exe.display()))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr });
        bail!("auditpol failed ({}): {}", out.status, msg.trim());
    }
    Ok(())
}

/// Sliding-window failure counter per IP.
#[derive(Debug, Default)]
pub struct Tracker {
    hits: HashMap<String, Vec<DateTime<Utc>>>,
}

impl Tracker {
    /// Above this many tracked IPs, stale entries are swept on the next `record`.
    const SWEEP_AT: usize = 4096;

    /// Record one failure. Returns Some(count) when the IP reaches the threshold inside the window
    /// (and forgets that IP's history), else None.
    pub fn record(&mut self, ip: &str, time: DateTime<Utc>, cfg: &BruteForceSettings) -> Option<u32> {
        if cfg.threshold == 0 {
            return None;
        }
        let cutoff = time - Duration::minutes(i64::from(cfg.window_minutes));
        if self.hits.len() >= Self::SWEEP_AT {
            self.hits.retain(|_, times| times.iter().any(|t| *t >= cutoff));
        }
        let times = self.hits.entry(ip.to_string()).or_default();
        times.push(time);
        times.retain(|t| *t >= cutoff);
        let count = u32::try_from(times.len()).unwrap_or(u32::MAX);
        if count >= cfg.threshold {
            self.hits.remove(ip);
            Some(count)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const SAMPLE: &str = r#"<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Microsoft-Windows-Security-Auditing' Guid='{54849625-5478-4994-a5ba-3e3b0328c30d}'/><EventID>4625</EventID><Version>0</Version><Level>0</Level><Task>12544</Task><Opcode>0</Opcode><Keywords>0x8010000000000000</Keywords><TimeCreated SystemTime='2026-12-17T08:15:42.1234567Z'/><EventRecordID>987654</EventRecordID><Correlation ActivityID='{a1b2c3d4-0000-0000-0000-000000000000}'/><Execution ProcessID='812' ThreadID='4500'/><Channel>Security</Channel><Computer>SRV01</Computer><Security/></System><EventData><Data Name='SubjectUserSid'>S-1-0-0</Data><Data Name='SubjectUserName'>-</Data><Data Name='SubjectDomainName'>-</Data><Data Name='SubjectLogonId'>0x0</Data><Data Name='TargetUserSid'>S-1-0-0</Data><Data Name='TargetUserName'>administrator</Data><Data Name='TargetDomainName'></Data><Data Name='Status'>0xc000006d</Data><Data Name='FailureReason'>%%2313</Data><Data Name='SubStatus'>0xc000006a</Data><Data Name='LogonType'>3</Data><Data Name='LogonProcessName'>NtLmSsp </Data><Data Name='AuthenticationPackageName'>NTLM</Data><Data Name='WorkstationName'>-</Data><Data Name='TransmittedServices'>-</Data><Data Name='LmPackageName'>-</Data><Data Name='KeyLength'>0</Data><Data Name='ProcessId'>0x0</Data><Data Name='ProcessName'>-</Data><Data Name='IpAddress'>203.0.113.45</Data><Data Name='IpPort'>51234</Data></EventData></Event>"#;

    fn cfg(threshold: u32, window_minutes: u32) -> BruteForceSettings {
        BruteForceSettings { enabled: true, threshold, window_minutes, ban_minutes: 60 }
    }

    fn t(min: i64, sec: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 17, 10, 0, sec).single().expect("valid") + Duration::minutes(min)
    }

    #[test]
    fn parses_sample_event() {
        let ev = parse_failed_logon(SAMPLE).expect("parsed");
        assert_eq!(ev.record_id, 987654);
        assert_eq!(ev.ip, "203.0.113.45");
        assert_eq!(ev.user, "administrator");
        assert_eq!(ev.time, Utc.with_ymd_and_hms(2026, 12, 17, 8, 15, 42).single().expect("valid") + Duration::nanoseconds(123_456_700));
    }

    #[test]
    fn double_quotes_and_mapped_ipv4() {
        let xml = SAMPLE.replace('\'', "\"").replace(">203.0.113.45<", ">::ffff:198.51.100.7<");
        let ev = parse_failed_logon(&xml).expect("parsed");
        assert_eq!(ev.ip, "198.51.100.7");
        assert_eq!(ev.user, "administrator");
        assert_eq!(ev.record_id, 987654);
    }

    #[test]
    fn skips_missing_or_bad_ip() {
        for ip in ["-", "", "10.0.0"] {
            let xml = SAMPLE.replace("203.0.113.45", ip);
            assert!(parse_failed_logon(&xml).is_none(), "ip {ip:?} should be skipped");
        }
        let self_closing = SAMPLE.replace("<Data Name='IpAddress'>203.0.113.45</Data>", "<Data Name='IpAddress'/>");
        assert!(parse_failed_logon(&self_closing).is_none());
    }

    #[test]
    fn ipv6_source_counts_as_its_network() {
        let xml = SAMPLE.replace("203.0.113.45", "2001:db8:1:2:aaaa::5");
        assert_eq!(parse_failed_logon(&xml).expect("parsed").ip, "2001:db8:1:2::/64");
    }

    #[test]
    fn empty_and_escaped_values() {
        assert_eq!(data_value(SAMPLE, "TargetDomainName").as_deref(), Some(""));
        let xml = SAMPLE.replace(">administrator<", ">a&amp;b<");
        assert_eq!(data_value(&xml, "TargetUserName").as_deref(), Some("a&b"));
        assert_eq!(data_value(SAMPLE, "NoSuchField"), None);
    }

    #[test]
    fn tracker_crosses_threshold_and_resets() {
        let mut tr = Tracker::default();
        let c = cfg(3, 10);
        assert_eq!(tr.record("1.2.3.4", t(0, 0), &c), None);
        assert_eq!(tr.record("1.2.3.4", t(1, 0), &c), None);
        assert_eq!(tr.record("1.2.3.4", t(2, 0), &c), Some(3));
        // history forgotten after the trigger
        assert_eq!(tr.record("1.2.3.4", t(3, 0), &c), None);
    }

    #[test]
    fn tracker_window_expiry() {
        let mut tr = Tracker::default();
        let c = cfg(3, 10);
        assert_eq!(tr.record("1.2.3.4", t(0, 0), &c), None);
        assert_eq!(tr.record("1.2.3.4", t(5, 0), &c), None);
        // first hit is now older than 10 minutes → only 2 in window
        assert_eq!(tr.record("1.2.3.4", t(10, 1), &c), None);
        assert_eq!(tr.record("1.2.3.4", t(11, 0), &c), Some(3));
    }

    #[test]
    fn tracker_ips_independent() {
        let mut tr = Tracker::default();
        let c = cfg(2, 10);
        assert_eq!(tr.record("1.1.1.1", t(0, 0), &c), None);
        assert_eq!(tr.record("2.2.2.2", t(0, 1), &c), None);
        assert_eq!(tr.record("2.2.2.2", t(0, 2), &c), Some(2));
        assert_eq!(tr.record("1.1.1.1", t(0, 3), &c), Some(2));
    }

    #[test]
    fn tracker_threshold_zero_disabled() {
        let mut tr = Tracker::default();
        let c = cfg(0, 10);
        for i in 0..50 {
            assert_eq!(tr.record("1.2.3.4", t(0, i), &c), None);
        }
        assert!(tr.hits.is_empty());
    }

    #[test]
    #[ignore = "reads the Security log: requires elevation"]
    fn reads_security_log() {
        let last = latest_record_id().expect("latest id");
        assert!(last > 0);
        read_failed_logons_since(last.saturating_sub(10_000)).expect("read 4625");
    }
}
