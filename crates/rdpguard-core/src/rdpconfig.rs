//! RDP listener settings (registry): on/off, port, NLA, security layer, encryption level.
//!
//! Every change is provisional: unless `confirm` is called within `CONFIRM_SECS`, the service puts
//! the last confirmed settings back. A wrong port or security setting on a remote server can
//! otherwise lock the admin out for good. The pending state is persisted, so a service restart or
//! a reboot in between still reverts.

use crate::store;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_DWORD};

pub const CONFIRM_SECS: i64 = 180;

const TS_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server");
const RDP_TCP_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp");
/// Group Policy values here override the local ones above.
const POLICY_KEY: PCWSTR = w!(r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecurityLayer {
    /// Native RDP encryption, no TLS. Server identity is not verified; NLA is impossible.
    Rdp,
    Negotiate,
    Tls,
}

impl SecurityLayer {
    fn from_reg(v: u32) -> Self {
        match v {
            0 => Self::Rdp,
            1 => Self::Negotiate,
            _ => Self::Tls,
        }
    }
    fn reg(self) -> u32 {
        self as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encryption {
    Low,
    ClientCompatible,
    High,
    Fips,
}

impl Encryption {
    fn from_reg(v: u32) -> Self {
        match v {
            1 => Self::Low,
            3 => Self::High,
            4 => Self::Fips,
            _ => Self::ClientCompatible,
        }
    }
    fn reg(self) -> u32 {
        self as u32 + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpConfig {
    pub enabled: bool,
    pub port: u16,
    pub nla: bool,
    pub security: SecurityLayer,
    pub encryption: Encryption,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RdpConfigView {
    pub config: RdpConfig,
    /// Fields fixed by Group Policy ("enabled", "nla", "security", "encryption"): read-only here.
    pub policy: Vec<String>,
    /// Set while a change waits for confirmation; the previous settings return at this time.
    pub pending_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RdpPending {
    pub previous: RdpConfig,
    pub deadline: DateTime<Utc>,
}

// Serializes set / confirm / revert so a revert never interleaves with a new change.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn local(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    crate::sessions::read_hklm_dword(key, name)
}

fn policy(name: PCWSTR) -> Option<u32> {
    local(POLICY_KEY, name)
}

/// The effective settings: a Group Policy value wins over the local one. Missing values read as
/// the Windows defaults (TLS, client-compatible encryption).
pub fn read() -> RdpConfig {
    let eff = |key, name| policy(name).or_else(|| local(key, name));
    RdpConfig {
        enabled: eff(TS_KEY, w!("fDenyTSConnections")).is_some_and(|v| v == 0),
        port: crate::sessions::rdp_port().unwrap_or(crate::DEFAULT_RDP_PORT),
        nla: eff(RDP_TCP_KEY, w!("UserAuthentication")).is_some_and(|v| v == 1),
        security: SecurityLayer::from_reg(eff(RDP_TCP_KEY, w!("SecurityLayer")).unwrap_or(2)),
        encryption: Encryption::from_reg(eff(RDP_TCP_KEY, w!("MinEncryptionLevel")).unwrap_or(2)),
    }
}

fn policy_fields() -> Vec<String> {
    [
        ("enabled", w!("fDenyTSConnections")),
        ("nla", w!("UserAuthentication")),
        ("security", w!("SecurityLayer")),
        ("encryption", w!("MinEncryptionLevel")),
    ]
    .into_iter()
    .filter(|(_, name)| policy(*name).is_some())
    .map(|(field, _)| field.to_string())
    .collect()
}

pub fn view() -> RdpConfigView {
    RdpConfigView { config: read(), policy: policy_fields(), pending_until: store::rdp_pending().map(|p| p.deadline) }
}

/// Names of the fields that differ.
fn changed(a: &RdpConfig, b: &RdpConfig) -> Vec<&'static str> {
    [
        ("enabled", a.enabled != b.enabled),
        ("port", a.port != b.port),
        ("nla", a.nla != b.nla),
        ("security", a.security != b.security),
        ("encryption", a.encryption != b.encryption),
    ]
    .into_iter()
    .filter(|(_, d)| *d)
    .map(|(f, _)| f)
    .collect()
}

/// Rules that hold whatever the machine looks like (unit-tested).
fn check(new: &RdpConfig, cur: &RdpConfig, policy: &[String]) -> Result<()> {
    if new.port == 0 {
        bail!("Port 0 is not valid.");
    }
    // Only when this change makes the pair: Windows or a policy may already hold it, and then it must
    // not block a change of the port or turning RDP on or off.
    if new.nla && new.security == SecurityLayer::Rdp && (new.nla, new.security) != (cur.nla, cur.security) {
        bail!("NLA needs the Negotiate or TLS security layer.");
    }
    if let Some(f) = changed(new, cur).into_iter().find(|f| policy.iter().any(|p| p == f)) {
        bail!("'{f}' is set by Group Policy on this machine; change it there.");
    }
    Ok(())
}

fn set_dword(key: PCWSTR, name: PCWSTR, value: u32) -> Result<()> {
    let bytes = value.to_le_bytes();
    // SAFETY: static NUL-terminated key/value names; the data pointer covers 4 live bytes.
    unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_DWORD.0, Some(bytes.as_ptr().cast()), 4) }
        .ok()
        .context("writing the RDP settings to the registry")
}

/// Write the registry values that differ from `cur`.
fn write_values(new: &RdpConfig, cur: &RdpConfig) -> Result<()> {
    if new.enabled != cur.enabled {
        set_dword(TS_KEY, w!("fDenyTSConnections"), u32::from(!new.enabled))?;
    }
    if new.port != cur.port {
        set_dword(RDP_TCP_KEY, w!("PortNumber"), u32::from(new.port))?;
    }
    if new.nla != cur.nla {
        set_dword(RDP_TCP_KEY, w!("UserAuthentication"), u32::from(new.nla))?;
    }
    if new.security != cur.security {
        set_dword(RDP_TCP_KEY, w!("SecurityLayer"), new.security.reg())?;
    }
    if new.encryption != cur.encryption {
        set_dword(RDP_TCP_KEY, w!("MinEncryptionLevel"), new.encryption.reg())?;
    }
    Ok(())
}

/// Registry, then (for a port change) the firewall rules and a restart of Remote Desktop Services,
/// which drops current connections. Any failure restores `cur`.
fn write(new: &RdpConfig, cur: &RdpConfig) -> Result<()> {
    let result = write_values(new, cur).and_then(|()| {
        if new.port != cur.port {
            crate::firewall::retarget_port(cur.port, new.port)?;
            crate::service::restart_rdp_service()?;
        }
        Ok(())
    });
    if let Err(e) = result {
        let _ = write_values(cur, new);
        if new.port != cur.port {
            let _ = crate::firewall::retarget_port(new.port, cur.port);
            let _ = crate::service::restart_rdp_service();
        }
        return Err(e.context("the previous RDP settings were restored"));
    }
    if new.enabled && !cur.enabled {
        // Turning RDP on: make sure the rules carry the current scope.
        if let Err(e) = crate::firewall::apply_after_enable() {
            crate::warn!("Re-applying the RDP scope after enabling Remote Desktop failed: {e:#}");
        }
    }
    Ok(())
}

/// Apply `new` provisionally. It reverts to the last confirmed settings unless `confirm` follows
/// within `CONFIRM_SECS`.
pub fn set(new: RdpConfig) -> Result<RdpConfigView> {
    let _g = lock();
    let cur = read();
    let diff = changed(&new, &cur);
    if diff.is_empty() {
        return Ok(view());
    }
    check(&new, &cur, &policy_fields())?;
    if new.port != cur.port && std::net::TcpListener::bind(("0.0.0.0", new.port)).is_err() {
        bail!("Port {} is already in use on this machine.", new.port);
    }
    write(&new, &cur)?;
    // A second change before confirming still falls back to the last *confirmed* settings.
    let previous = store::rdp_pending().map_or(cur, |p| p.previous);
    if new == previous {
        // Changed back to the confirmed settings by hand: nothing left to confirm.
        store::set_rdp_pending(None)?;
        crate::info!("RDP settings changed back to the confirmed ones ({})", diff.join(", "));
        return Ok(view());
    }
    store::set_rdp_pending(Some(&RdpPending { previous, deadline: Utc::now() + Duration::seconds(CONFIRM_SECS) }))?;
    crate::info!("RDP settings changed ({}); waiting {CONFIRM_SECS}s for confirmation", diff.join(", "));
    Ok(view())
}

/// Keep the provisional settings. False when nothing was pending.
pub fn confirm() -> Result<bool> {
    let _g = lock();
    if store::rdp_pending().is_none() {
        return Ok(false);
    }
    store::set_rdp_pending(None)?;
    crate::info!("RDP settings confirmed");
    Ok(true)
}

/// Service loop: put the previous settings back once an unconfirmed change runs out of time.
/// On failure the deadline moves a minute on, so a stuck revert retries without flooding the log.
pub fn revert_if_expired() -> Result<()> {
    let _g = lock();
    let Some(p) = store::rdp_pending() else { return Ok(()) };
    if p.deadline > Utc::now() {
        return Ok(());
    }
    if let Err(e) = write(&p.previous, &read()) {
        store::set_rdp_pending(Some(&RdpPending { deadline: Utc::now() + Duration::seconds(60), ..p }))?;
        return Err(e.context("reverting unconfirmed RDP settings (retrying in 60s)"));
    }
    store::set_rdp_pending(None)?;
    crate::warn!("RDP settings were not confirmed in time; the previous settings are back");
    crate::telegram::alert("RdpGuard: RDP settings were not confirmed and have been reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RdpConfig {
        RdpConfig {
            enabled: true,
            port: 3389,
            nla: true,
            security: SecurityLayer::Negotiate,
            encryption: Encryption::ClientCompatible,
        }
    }

    #[test]
    fn registry_codes_round_trip() {
        for s in [SecurityLayer::Rdp, SecurityLayer::Negotiate, SecurityLayer::Tls] {
            assert_eq!(SecurityLayer::from_reg(s.reg()), s);
        }
        for e in [Encryption::Low, Encryption::ClientCompatible, Encryption::High, Encryption::Fips] {
            assert_eq!(Encryption::from_reg(e.reg()), e);
        }
        assert_eq!(Encryption::High.reg(), 3);
        assert_eq!(SecurityLayer::Tls.reg(), 2);
    }

    #[test]
    fn checks() {
        let cur = cfg();
        assert!(check(&RdpConfig { port: 3390, ..cur }, &cur, &[]).is_ok());
        assert!(check(&RdpConfig { port: 0, ..cur }, &cur, &[]).is_err());
        assert!(check(&RdpConfig { security: SecurityLayer::Rdp, ..cur }, &cur, &[]).is_err());
        assert!(check(&RdpConfig { security: SecurityLayer::Rdp, nla: false, ..cur }, &cur, &[]).is_ok());
        let odd = RdpConfig { security: SecurityLayer::Rdp, ..cur };
        assert!(check(&RdpConfig { port: 3390, ..odd }, &odd, &[]).is_ok());
        let gpo = vec!["nla".to_string()];
        assert!(check(&RdpConfig { nla: false, ..cur }, &cur, &gpo).is_err());
        // A policy-locked field that is not being changed does not block other changes.
        assert!(check(&RdpConfig { port: 3390, ..cur }, &cur, &gpo).is_ok());
    }

    #[test]
    fn changed_fields() {
        let a = cfg();
        assert!(changed(&a, &a).is_empty());
        assert_eq!(changed(&RdpConfig { port: 1, enabled: false, ..a }, &a), ["enabled", "port"]);
    }
}
