//! RDP session behaviour: time limits, sessions per user, shadowing, device redirection, start
//! program, logon-screen hardening and transport/performance options.
//!
//! These cannot lock the admin out of RDP (unlike `rdpconfig`), so they apply directly and affect
//! new connections. Where a Group Policy value exists it wins and the field is read-only here.
//! Options that only exist as policy values (UDP, AVC444, keep-alive, PnP redirection) are written
//! to the policy key; the names RdpGuard wrote are remembered so they are not mistaken for a GPO.

use crate::{reg, store};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};

const TS_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server");
const RDP_TCP_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp");
const POLICY_KEY: PCWSTR = w!(r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services");
const SYSTEM_POLICY_KEY: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");

/// Time limits are stored in milliseconds in a DWORD: about 49 days at most.
pub const MAX_LIMIT_MINUTES: u32 = 71_000;
const UNLIMITED_INSTANCES: u32 = u32::MAX;
/// "Unlimited" as Windows Server and the Group Policy editor write it.
const UNLIMITED_INSTANCES_SERVER: u32 = 999_999;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShadowMode {
    Disabled,
    ControlWithConsent,
    ControlWithoutConsent,
    ViewWithConsent,
    ViewWithoutConsent,
}

impl ShadowMode {
    pub const ALL: [ShadowMode; 5] = [
        Self::Disabled,
        Self::ControlWithConsent,
        Self::ControlWithoutConsent,
        Self::ViewWithConsent,
        Self::ViewWithoutConsent,
    ];
    fn from_reg(v: u32) -> Self {
        Self::ALL.get(v as usize).copied().unwrap_or(Self::ControlWithConsent)
    }
    fn reg(self) -> u32 {
        self as u32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpExtras {
    // ---- sessions (None = no limit)
    pub idle_limit_min: Option<u32>,
    pub disconnected_limit_min: Option<u32>,
    pub session_limit_min: Option<u32>,
    /// At a limit (or a broken connection): end the session instead of disconnecting it.
    pub end_on_limit: bool,
    pub single_session_per_user: bool,
    /// None = unlimited.
    pub max_connections: Option<u32>,
    pub shadow: ShadowMode,
    // ---- device redirection (true = allowed)
    pub clipboard: bool,
    pub drives: bool,
    pub printers: bool,
    pub audio: bool,
    pub audio_capture: bool,
    pub com_ports: bool,
    pub pnp: bool,
    /// Program that runs instead of the desktop. None = normal desktop.
    pub initial_program: Option<String>,
    // ---- hardening
    pub hide_last_user: bool,
    // ---- transport / performance
    pub udp: bool,
    pub avc444: bool,
    /// None = keep-alive not configured.
    pub keep_alive_min: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RdpExtrasView {
    pub extras: RdpExtras,
    /// Field names fixed by Group Policy (see `FIELDS`).
    pub policy: Vec<String>,
    /// Windows Server edition (several defaults and the test session differ).
    pub is_server: bool,
}

/// Field name → the policy value names that override it.
const FIELDS: &[(&str, &[&str])] = &[
    ("idle_limit", &["MaxIdleTime"]),
    ("disconnected_limit", &["MaxDisconnectionTime"]),
    ("session_limit", &["MaxConnectionTime"]),
    ("end_on_limit", &["fResetBroken"]),
    ("single_session", &["fSingleSessionPerUser"]),
    ("max_connections", &["MaxInstanceCount"]),
    ("shadow", &["Shadow"]),
    ("clipboard", &["fDisableClip"]),
    ("drives", &["fDisableCdm"]),
    ("printers", &["fDisableCpm"]),
    ("audio", &["fDisableCam"]),
    ("audio_capture", &["fDisableAudioCapture"]),
    ("com_ports", &["fDisableCcm"]),
    ("pnp", &["fDisablePNPRedir"]),
    ("initial_program", &["InitialProgram"]),
    ("udp", &["SelectTransport"]),
    ("avc444", &["AVC444ModePreferred", "AVCHardwareEncodePreferred"]),
    ("keep_alive", &["KeepAliveEnable", "KeepAliveInterval"]),
];

fn wide(name: &str) -> windows::core::HSTRING {
    windows::core::HSTRING::from(name)
}

fn policy_dword(name: &str) -> Option<u32> {
    let n = wide(name);
    reg::dword(POLICY_KEY, PCWSTR(n.as_ptr()))
}

fn policy_present(name: &str) -> bool {
    let n = wide(name);
    policy_dword(name).is_some() || reg::string(POLICY_KEY, PCWSTR(n.as_ptr())).is_some()
}

/// Fields whose policy values exist and were not written by RdpGuard.
fn locked_fields() -> Vec<String> {
    let owned = store::owned_policy();
    FIELDS
        .iter()
        .filter(|(_, names)| names.iter().any(|n| policy_present(n) && !owned.iter().any(|o| o == n)))
        .map(|(f, _)| f.to_string())
        .collect()
}

pub fn is_server() -> bool {
    matches!(reg::product_type().as_str(), "ServerNT" | "LanmanNT")
}

// ---------------------------------------------------------------- read

/// MaxInstanceCount as a limit; None = unlimited.
fn connection_limit(raw: Option<u32>) -> Option<u32> {
    raw.filter(|v| !matches!(*v, 0 | UNLIMITED_INSTANCES | UNLIMITED_INSTANCES_SERVER))
}

/// A limit: the policy value wins; else the listener's own value when it does not inherit the
/// per-user setting. 0 = no limit.
fn read_limit(name: PCWSTR, inherit: PCWSTR, policy: &str) -> Option<u32> {
    let ms = match policy_dword(policy) {
        Some(v) => v,
        None if reg::dword(RDP_TCP_KEY, inherit) == Some(0) => reg::dword(RDP_TCP_KEY, name).unwrap_or(0),
        None => 0,
    };
    (ms > 0).then(|| ms.div_ceil(60_000))
}

/// A redirection switch: true = allowed. Policy wins over the listener value.
fn read_allowed(name: PCWSTR, policy: &str) -> bool {
    policy_dword(policy).or_else(|| reg::dword(RDP_TCP_KEY, name)).unwrap_or(0) == 0
}

pub fn read() -> RdpExtras {
    let initial_program = match reg::string(POLICY_KEY, w!("InitialProgram")) {
        Some(p) => Some(p),
        None if reg::dword(RDP_TCP_KEY, w!("fInheritInitialProgram")) == Some(0) => {
            reg::string(RDP_TCP_KEY, w!("InitialProgram"))
        }
        None => None,
    }
    .filter(|p| !p.trim().is_empty());
    let max = policy_dword("MaxInstanceCount").or_else(|| reg::dword(RDP_TCP_KEY, w!("MaxInstanceCount")));
    let shadow = policy_dword("Shadow").or_else(|| {
        (reg::dword(RDP_TCP_KEY, w!("fInheritShadow")) == Some(0)).then(|| reg::dword(RDP_TCP_KEY, w!("Shadow"))).flatten()
    });
    RdpExtras {
        idle_limit_min: read_limit(w!("MaxIdleTime"), w!("fInheritMaxIdleTime"), "MaxIdleTime"),
        disconnected_limit_min: read_limit(w!("MaxDisconnectionTime"), w!("fInheritMaxDisconnectionTime"), "MaxDisconnectionTime"),
        session_limit_min: read_limit(w!("MaxConnectionTime"), w!("fInheritMaxSessionTime"), "MaxConnectionTime"),
        end_on_limit: policy_dword("fResetBroken")
            .or_else(|| (reg::dword(RDP_TCP_KEY, w!("fInheritResetBroken")) == Some(0)).then(|| reg::dword(RDP_TCP_KEY, w!("fResetBroken"))).flatten())
            .is_some_and(|v| v == 1),
        single_session_per_user: policy_dword("fSingleSessionPerUser")
            .or_else(|| reg::dword(TS_KEY, w!("fSingleSessionPerUser")))
            .is_some_and(|v| v == 1),
        max_connections: connection_limit(max),
        shadow: shadow.map_or(ShadowMode::ControlWithConsent, ShadowMode::from_reg),
        clipboard: read_allowed(w!("fDisableClip"), "fDisableClip"),
        drives: read_allowed(w!("fDisableCdm"), "fDisableCdm"),
        printers: read_allowed(w!("fDisableCpm"), "fDisableCpm"),
        audio: read_allowed(w!("fDisableCam"), "fDisableCam"),
        audio_capture: read_allowed(w!("fDisableAudioCapture"), "fDisableAudioCapture"),
        com_ports: read_allowed(w!("fDisableCcm"), "fDisableCcm"),
        pnp: policy_dword("fDisablePNPRedir").unwrap_or(0) == 0,
        initial_program,
        hide_last_user: reg::dword(SYSTEM_POLICY_KEY, w!("DontDisplayLastUserName")).is_some_and(|v| v == 1),
        udp: policy_dword("SelectTransport") != Some(1),
        avc444: policy_dword("AVC444ModePreferred") == Some(1),
        keep_alive_min: (policy_dword("KeepAliveEnable") == Some(1)).then(|| policy_dword("KeepAliveInterval").unwrap_or(1).max(1)),
    }
}

pub fn view() -> RdpExtrasView {
    RdpExtrasView { extras: read(), policy: locked_fields(), is_server: is_server() }
}

// ---------------------------------------------------------------- validate (unit-tested)

fn changed(a: &RdpExtras, b: &RdpExtras) -> Vec<&'static str> {
    [
        ("idle_limit", a.idle_limit_min != b.idle_limit_min),
        ("disconnected_limit", a.disconnected_limit_min != b.disconnected_limit_min),
        ("session_limit", a.session_limit_min != b.session_limit_min),
        ("end_on_limit", a.end_on_limit != b.end_on_limit),
        ("single_session", a.single_session_per_user != b.single_session_per_user),
        ("max_connections", a.max_connections != b.max_connections),
        ("shadow", a.shadow != b.shadow),
        ("clipboard", a.clipboard != b.clipboard),
        ("drives", a.drives != b.drives),
        ("printers", a.printers != b.printers),
        ("audio", a.audio != b.audio),
        ("audio_capture", a.audio_capture != b.audio_capture),
        ("com_ports", a.com_ports != b.com_ports),
        ("pnp", a.pnp != b.pnp),
        ("initial_program", a.initial_program != b.initial_program),
        ("hide_last_user", a.hide_last_user != b.hide_last_user),
        ("udp", a.udp != b.udp),
        ("avc444", a.avc444 != b.avc444),
        ("keep_alive", a.keep_alive_min != b.keep_alive_min),
    ]
    .into_iter()
    .filter(|(_, d)| *d)
    .map(|(f, _)| f)
    .collect()
}

/// Only the changed fields: a value Windows or another tool already set may lie outside our ranges,
/// and must not block a change of something else.
fn check(new: &RdpExtras, cur: &RdpExtras, locked: &[String], program_exists: impl Fn(&str) -> bool) -> Result<()> {
    let diff = changed(new, cur);
    for (field, name, v) in [
        ("idle_limit", "idle", new.idle_limit_min),
        ("disconnected_limit", "disconnected", new.disconnected_limit_min),
        ("session_limit", "session", new.session_limit_min),
    ] {
        if let Some(m) = v.filter(|_| diff.contains(&field)) {
            if !(1..=MAX_LIMIT_MINUTES).contains(&m) {
                bail!("The {name} limit must be 1 to {MAX_LIMIT_MINUTES} minutes.");
            }
        }
    }
    if diff.contains(&"max_connections") && new.max_connections.is_some_and(|m| !(1..=100_000).contains(&m)) {
        bail!("Maximum connections must be 1 to 100000.");
    }
    if diff.contains(&"keep_alive") && new.keep_alive_min.is_some_and(|m| !(1..=999).contains(&m)) {
        bail!("The keep-alive interval must be 1 to 999 minutes.");
    }
    if let Some(p) = new.initial_program.as_ref().filter(|_| diff.contains(&"initial_program")) {
        let p = p.trim();
        if p.len() > 260 || p.contains(['"', '\0']) || !p.to_ascii_lowercase().ends_with(".exe") {
            bail!("The start program must be the full path of an .exe file, without quotes or arguments.");
        }
        if !program_exists(p) {
            bail!("The start program {p} does not exist.");
        }
    }
    if let Some(f) = diff.into_iter().find(|f| locked.iter().any(|l| l == f)) {
        bail!("'{f}' is set by Group Policy on this machine; change it there.");
    }
    Ok(())
}

// ---------------------------------------------------------------- write

fn write_limit(v: Option<u32>, name: PCWSTR, inherit: PCWSTR) -> Result<()> {
    match v {
        Some(m) => {
            reg::set_dword(RDP_TCP_KEY, name, m * 60_000)?;
            reg::set_dword(RDP_TCP_KEY, inherit, 0)
        }
        None => {
            reg::set_dword(RDP_TCP_KEY, name, 0)?;
            reg::set_dword(RDP_TCP_KEY, inherit, 1)
        }
    }
}

fn write_allowed(allowed: bool, name: PCWSTR) -> Result<()> {
    reg::set_dword(RDP_TCP_KEY, name, u32::from(!allowed))
}

/// Write (Some) or remove (None) a policy-only value and remember that RdpGuard owns it.
fn write_policy(name: &str, value: Option<u32>, owned: &mut Vec<String>) -> Result<()> {
    let n = wide(name);
    match value {
        Some(v) => {
            reg::set_dword(POLICY_KEY, PCWSTR(n.as_ptr()), v)?;
            if !owned.iter().any(|o| o == name) {
                owned.push(name.to_string());
            }
        }
        None => {
            reg::delete(POLICY_KEY, PCWSTR(n.as_ptr()))?;
            owned.retain(|o| o != name);
        }
    }
    Ok(())
}

fn write(new: &RdpExtras, diff: &[&str]) -> Result<()> {
    let mut owned = store::owned_policy();
    let result = (|| -> Result<()> {
        for f in diff {
            match *f {
                "idle_limit" => write_limit(new.idle_limit_min, w!("MaxIdleTime"), w!("fInheritMaxIdleTime"))?,
                "disconnected_limit" => {
                    write_limit(new.disconnected_limit_min, w!("MaxDisconnectionTime"), w!("fInheritMaxDisconnectionTime"))?
                }
                "session_limit" => write_limit(new.session_limit_min, w!("MaxConnectionTime"), w!("fInheritMaxSessionTime"))?,
                "end_on_limit" => {
                    reg::set_dword(RDP_TCP_KEY, w!("fResetBroken"), u32::from(new.end_on_limit))?;
                    reg::set_dword(RDP_TCP_KEY, w!("fInheritResetBroken"), 0)?;
                }
                "single_session" => reg::set_dword(TS_KEY, w!("fSingleSessionPerUser"), u32::from(new.single_session_per_user))?,
                "max_connections" => {
                    reg::set_dword(RDP_TCP_KEY, w!("MaxInstanceCount"), new.max_connections.unwrap_or(UNLIMITED_INSTANCES))?
                }
                "shadow" => {
                    reg::set_dword(RDP_TCP_KEY, w!("Shadow"), new.shadow.reg())?;
                    reg::set_dword(RDP_TCP_KEY, w!("fInheritShadow"), 0)?;
                }
                "clipboard" => write_allowed(new.clipboard, w!("fDisableClip"))?,
                "drives" => write_allowed(new.drives, w!("fDisableCdm"))?,
                "printers" => write_allowed(new.printers, w!("fDisableCpm"))?,
                "audio" => write_allowed(new.audio, w!("fDisableCam"))?,
                "audio_capture" => write_allowed(new.audio_capture, w!("fDisableAudioCapture"))?,
                "com_ports" => write_allowed(new.com_ports, w!("fDisableCcm"))?,
                "pnp" => write_policy("fDisablePNPRedir", (!new.pnp).then_some(1), &mut owned)?,
                "initial_program" => match &new.initial_program {
                    Some(p) => {
                        let p = p.trim();
                        let dir = std::path::Path::new(p).parent().map(|d| d.display().to_string()).unwrap_or_default();
                        reg::set_string(RDP_TCP_KEY, w!("InitialProgram"), p)?;
                        reg::set_string(RDP_TCP_KEY, w!("WorkDirectory"), &dir)?;
                        reg::set_dword(RDP_TCP_KEY, w!("fInheritInitialProgram"), 0)?;
                    }
                    None => {
                        reg::set_string(RDP_TCP_KEY, w!("InitialProgram"), "")?;
                        reg::set_string(RDP_TCP_KEY, w!("WorkDirectory"), "")?;
                        reg::set_dword(RDP_TCP_KEY, w!("fInheritInitialProgram"), 1)?;
                    }
                },
                "hide_last_user" => reg::set_dword(SYSTEM_POLICY_KEY, w!("DontDisplayLastUserName"), u32::from(new.hide_last_user))?,
                "udp" => write_policy("SelectTransport", (!new.udp).then_some(1), &mut owned)?,
                "avc444" => {
                    let v = new.avc444.then_some(1);
                    write_policy("AVC444ModePreferred", v, &mut owned)?;
                    write_policy("AVCHardwareEncodePreferred", v, &mut owned)?;
                }
                "keep_alive" => {
                    write_policy("KeepAliveEnable", new.keep_alive_min.map(|_| 1), &mut owned)?;
                    write_policy("KeepAliveInterval", new.keep_alive_min, &mut owned)?;
                }
                other => bail!("unknown field {other}"),
            }
        }
        Ok(())
    })();
    // Record ownership even after a partial failure, so values already written are not shown as GPO.
    store::set_owned_policy(&owned)?;
    result
}

// Serializes `set`: each one reads the current values, compares and writes.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Apply the fields of `new` that differ from the current settings.
pub fn set(new: RdpExtras) -> Result<RdpExtrasView> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cur = read();
    let diff = changed(&new, &cur);
    if diff.is_empty() {
        return Ok(view());
    }
    check(&new, &cur, &locked_fields(), |p| std::path::Path::new(p).is_file())?;
    write(&new, &diff)?;
    crate::info!("RDP session settings changed: {}", diff.join(", "));
    Ok(view())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> RdpExtras {
        RdpExtras {
            idle_limit_min: None,
            disconnected_limit_min: None,
            session_limit_min: None,
            end_on_limit: false,
            single_session_per_user: true,
            max_connections: None,
            shadow: ShadowMode::ControlWithConsent,
            clipboard: true,
            drives: true,
            printers: true,
            audio: true,
            audio_capture: true,
            com_ports: true,
            pnp: true,
            initial_program: None,
            hide_last_user: false,
            udp: true,
            avc444: false,
            keep_alive_min: None,
        }
    }

    #[test]
    fn reads_this_machine() {
        // Read-only: must not panic, and prints what it found for a manual check.
        println!("{:#?}\nlocked: {:?}\nserver: {}", read(), locked_fields(), is_server());
    }

    #[test]
    fn shadow_codes() {
        for m in ShadowMode::ALL {
            assert_eq!(ShadowMode::from_reg(m.reg()), m);
        }
        assert_eq!(ShadowMode::from_reg(99), ShadowMode::ControlWithConsent);
    }

    #[test]
    fn every_changed_field_is_known() {
        let a = base();
        let b = RdpExtras {
            idle_limit_min: Some(1),
            disconnected_limit_min: Some(1),
            session_limit_min: Some(1),
            end_on_limit: true,
            single_session_per_user: false,
            max_connections: Some(2),
            shadow: ShadowMode::Disabled,
            clipboard: false,
            drives: false,
            printers: false,
            audio: false,
            audio_capture: false,
            com_ports: false,
            pnp: false,
            initial_program: Some("C:\\x.exe".into()),
            hide_last_user: true,
            udp: false,
            avc444: true,
            keep_alive_min: Some(1),
        };
        let diff = changed(&b, &a);
        assert_eq!(diff.len(), 19);
        // Every field but the plain-registry hide_last_user maps to its policy names.
        for f in diff.iter().filter(|f| **f != "hide_last_user") {
            assert!(FIELDS.iter().any(|(n, _)| n == f), "{f} missing from FIELDS");
        }
    }

    #[test]
    fn values_set_elsewhere_do_not_block_other_changes() {
        assert_eq!(connection_limit(Some(999_999)), None);
        assert_eq!(connection_limit(Some(u32::MAX)), None);
        assert_eq!(connection_limit(Some(5)), Some(5));
        let cur = RdpExtras {
            idle_limit_min: Some(MAX_LIMIT_MINUTES + 500),
            max_connections: Some(500_000),
            keep_alive_min: Some(5_000),
            initial_program: Some("app.exe /arg".into()),
            ..base()
        };
        assert!(check(&RdpExtras { avc444: true, ..cur.clone() }, &cur, &[], |_| false).is_ok());
        assert!(check(&RdpExtras { max_connections: Some(500_001), ..cur.clone() }, &cur, &[], |_| false).is_err());
    }

    #[test]
    fn checks() {
        let cur = base();
        let yes = |_: &str| true;
        let no = |_: &str| false;
        assert!(check(&RdpExtras { idle_limit_min: Some(30), ..cur.clone() }, &cur, &[], yes).is_ok());
        assert!(check(&RdpExtras { idle_limit_min: Some(0), ..cur.clone() }, &cur, &[], yes).is_err());
        assert!(check(&RdpExtras { idle_limit_min: Some(MAX_LIMIT_MINUTES + 1), ..cur.clone() }, &cur, &[], yes).is_err());
        assert!(check(&RdpExtras { max_connections: Some(0), ..cur.clone() }, &cur, &[], yes).is_err());
        assert!(check(&RdpExtras { keep_alive_min: Some(1000), ..cur.clone() }, &cur, &[], yes).is_err());
        let prog = |p: &str| RdpExtras { initial_program: Some(p.into()), ..cur.clone() };
        assert!(check(&prog("C:\\Tools\\app.exe"), &cur, &[], yes).is_ok());
        assert!(check(&prog("C:\\Tools\\app.exe"), &cur, &[], no).is_err());
        assert!(check(&prog("\"C:\\Tools\\app.exe\""), &cur, &[], yes).is_err());
        assert!(check(&prog("C:\\Tools\\script.bat"), &cur, &[], yes).is_err());
        let gpo = vec!["clipboard".to_string()];
        assert!(check(&RdpExtras { clipboard: false, ..cur.clone() }, &cur, &gpo, yes).is_err());
        assert!(check(&RdpExtras { drives: false, ..cur.clone() }, &cur, &gpo, yes).is_ok());
    }
}

// ---------------------------------------------------------------- licensing (Windows Server)

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Licensing {
    pub is_server: bool,
    /// The Remote Desktop Session Host role is installed (more than 2 admin sessions need licenses).
    pub session_host: Option<bool>,
    /// Win32_TerminalServiceSetting.LicensingType: 2 per device, 4 per user, 5 not configured, ...
    pub licensing_type: Option<u32>,
    /// Days left in the RDS licensing grace period (Session Host only).
    pub grace_days: Option<i64>,
    /// Why some values are missing.
    pub note: Option<String>,
}

/// Parse "mode|type|days|rv" printed by the PowerShell query (unit-tested).
fn parse_licensing(out: &str) -> (Option<bool>, Option<u32>, Option<i64>) {
    let parts: Vec<&str> = out.trim().split('|').map(str::trim).collect();
    let num = |i: usize| parts.get(i).and_then(|s| s.parse::<i64>().ok());
    let session_host = num(0).map(|m| m == 1);
    let licensing_type = num(1).and_then(|v| u32::try_from(v).ok());
    // GetGracePeriodDays succeeds (ReturnValue 0) only on a Session Host.
    let grace = if num(3) == Some(0) && session_host == Some(true) { num(2) } else { None };
    (session_host, licensing_type, grace)
}

/// Read the licensing state through the WMI TerminalServices provider. Slow (a PowerShell start),
/// so it runs only on request. Workstations have no RDS licensing.
pub fn licensing() -> Licensing {
    if !is_server() {
        return Licensing { is_server: false, note: Some("Not a Windows Server: RDS licensing does not apply.".into()), ..Default::default() };
    }
    const SCRIPT: &str = "$ErrorActionPreference='Stop'; \
        $s = Get-CimInstance -Namespace root/cimv2/TerminalServices -ClassName Win32_TerminalServiceSetting; \
        $g = $null; try { $g = Invoke-CimMethod -InputObject $s -MethodName GetGracePeriodDays } catch {}; \
        '{0}|{1}|{2}|{3}' -f $s.TerminalServerMode, $s.LicensingType, $g.DaysLeft, $g.ReturnValue";
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let (session_host, licensing_type, grace_days) = parse_licensing(&String::from_utf8_lossy(&o.stdout));
            Licensing { is_server: true, session_host, licensing_type, grace_days, note: None }
        }
        Ok(o) => Licensing {
            is_server: true,
            note: Some(format!("The licensing query failed: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").trim())),
            ..Default::default()
        },
        Err(e) => Licensing { is_server: true, note: Some(format!("PowerShell could not start: {e}")), ..Default::default() },
    }
}

#[cfg(test)]
mod licensing_tests {
    use super::parse_licensing;

    #[test]
    fn parses_query_output() {
        assert_eq!(parse_licensing("1|4|97|0\r\n"), (Some(true), Some(4), Some(97)));
        // Remote administration mode: no grace period even if a number shows up.
        assert_eq!(parse_licensing("0|5|0|1"), (Some(false), Some(5), None));
        assert_eq!(parse_licensing("garbage"), (None, None, None));
    }
}
