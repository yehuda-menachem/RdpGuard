//! Local accounts side of RDP: the account lockout policy and the "Remote Desktop Users" group.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::NetworkManagement::NetManagement::{
    NetApiBufferFree, NetLocalGroupAddMembers, NetLocalGroupDelMembers, NetLocalGroupGetMembers, NetUserModalsGet,
    NetUserModalsSet, LOCALGROUP_MEMBERS_INFO_2, LOCALGROUP_MEMBERS_INFO_3, USER_MODALS_INFO_3,
};
use windows::Win32::Security::{
    CreateWellKnownSid, LookupAccountNameW, LookupAccountSidW, WinBuiltinRemoteDesktopUsersSid, PSID,
    SECURITY_MAX_SID_SIZE, SID_NAME_USE,
};

const TIMEQ_FOREVER: u32 = u32::MAX;
const MAX_PREFERRED_LENGTH: u32 = u32::MAX;
const ERROR_MEMBER_IN_ALIAS: u32 = 1378;
const ERROR_MEMBER_NOT_IN_ALIAS: u32 = 1377;
const ERROR_NO_SUCH_MEMBER: u32 = 1387;

// ---------------------------------------------------------------- lockout policy

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockoutPolicy {
    /// Failed logons before the account locks. 0 = never lock.
    pub threshold: u32,
    /// Minutes the account stays locked. 0 = until an administrator unlocks it.
    pub duration_min: u32,
    /// Minutes after which the failed-logon counter resets.
    pub window_min: u32,
}

/// Rules Windows itself enforces (unit-tested), checked first for a readable message.
fn check_lockout(p: &LockoutPolicy) -> Result<()> {
    if p.threshold > 999 {
        bail!("The lockout threshold must be 0 to 999.");
    }
    if p.threshold == 0 {
        return Ok(());
    }
    if !(1..=99_999).contains(&p.window_min) {
        bail!("The counter reset time must be 1 to 99999 minutes.");
    }
    if p.duration_min > 99_999 {
        bail!("The lockout duration must be 0 (until unlocked) to 99999 minutes.");
    }
    if p.duration_min != 0 && p.duration_min < p.window_min {
        bail!("The lockout duration must be at least the counter reset time.");
    }
    Ok(())
}

fn net(rc: u32, what: &str) -> Result<()> {
    if rc != 0 {
        bail!("{what} failed: {} (code {rc})", std::io::Error::from_raw_os_error(rc as i32));
    }
    Ok(())
}

pub fn lockout() -> Result<LockoutPolicy> {
    let mut buf: *mut u8 = std::ptr::null_mut();
    // SAFETY: level 3 fills `buf` with a USER_MODALS_INFO_3 allocated by NetApi; freed below.
    net(unsafe { NetUserModalsGet(PCWSTR::null(), 3, &mut buf) }, "Reading the account lockout policy")?;
    // SAFETY: on success `buf` points to a valid USER_MODALS_INFO_3.
    let info = unsafe { *(buf as *const USER_MODALS_INFO_3) };
    // SAFETY: `buf` came from NetUserModalsGet and is freed once.
    unsafe { NetApiBufferFree(Some(buf as *const _)) };
    let min = |s: u32| s.div_ceil(60);
    Ok(LockoutPolicy {
        threshold: info.usrmod3_lockout_threshold,
        duration_min: if info.usrmod3_lockout_duration == TIMEQ_FOREVER { 0 } else { min(info.usrmod3_lockout_duration) },
        window_min: min(info.usrmod3_lockout_observation_window),
    })
}

pub fn set_lockout(p: LockoutPolicy) -> Result<LockoutPolicy> {
    check_lockout(&p)?;
    if crate::reg::product_type() == "LanmanNT" {
        bail!("This is a domain controller: the lockout policy here is the domain's. Change it in Group Policy.");
    }
    let cur = lockout()?;
    // With threshold 0 Windows ignores the other two; keep them as they are.
    let p = if p.threshold == 0 { LockoutPolicy { threshold: 0, ..cur } } else { p };
    let info = USER_MODALS_INFO_3 {
        usrmod3_lockout_duration: if p.duration_min == 0 { TIMEQ_FOREVER } else { p.duration_min * 60 },
        usrmod3_lockout_observation_window: p.window_min.max(1) * 60,
        usrmod3_lockout_threshold: p.threshold,
    };
    // SAFETY: `info` is a valid USER_MODALS_INFO_3 that outlives the call.
    net(
        unsafe { NetUserModalsSet(PCWSTR::null(), 3, &info as *const _ as *const u8, None) },
        "Changing the account lockout policy",
    )?;
    crate::info!("Account lockout policy: {} attempts, {} min lockout, {} min window", p.threshold, p.duration_min, p.window_min);
    lockout()
}

// ---------------------------------------------------------------- Remote Desktop Users

/// The local name of BUILTIN\Remote Desktop Users (the name is localized; the SID is not).
fn rdp_users_group() -> Result<String> {
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut size = SECURITY_MAX_SID_SIZE;
    let psid = PSID(sid.as_mut_ptr().cast());
    // SAFETY: `sid` is a buffer of SECURITY_MAX_SID_SIZE bytes; `size` holds its length.
    unsafe { CreateWellKnownSid(WinBuiltinRemoteDesktopUsersSid, None, Some(psid), &mut size) }?;
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut nlen, mut dlen) = (name.len() as u32, domain.len() as u32);
    let mut use_ = SID_NAME_USE::default();
    // SAFETY: buffers and their lengths describe live locals; `psid` points into `sid`.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            psid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut nlen,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut dlen,
            &mut use_,
        )
    }
    .context("looking up the Remote Desktop Users group")?;
    Ok(String::from_utf16_lossy(&name[..nlen as usize]))
}

/// Members as DOMAIN\name.
pub fn rdp_users() -> Result<Vec<String>> {
    let group = HSTRING::from(rdp_users_group()?);
    let mut buf: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    // SAFETY: level 2 returns an array of LOCALGROUP_MEMBERS_INFO_2 in `buf` (freed below).
    net(
        unsafe { NetLocalGroupGetMembers(PCWSTR::null(), &group, 2, &mut buf, MAX_PREFERRED_LENGTH, &mut read, &mut total, None) },
        "Reading the Remote Desktop Users group",
    )?;
    let mut out = Vec::with_capacity(read as usize);
    for i in 0..read as usize {
        // SAFETY: `buf` holds `read` consecutive LOCALGROUP_MEMBERS_INFO_2 entries.
        let e = unsafe { &*(buf as *const LOCALGROUP_MEMBERS_INFO_2).add(i) };
        // SAFETY: lgrmi2_domainandname is a NUL-terminated string inside `buf`.
        out.push(unsafe { e.lgrmi2_domainandname.to_string() }.unwrap_or_default());
    }
    if !buf.is_null() {
        // SAFETY: `buf` came from NetLocalGroupGetMembers and is freed once.
        unsafe { NetApiBufferFree(Some(buf as *const _)) };
    }
    out.sort_by_key(|s| s.to_lowercase());
    Ok(out)
}

/// A user or group name as typed: "name", "DOMAIN\name" or "name@domain". Nothing odd.
fn check_account_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() || n.len() > 256 || n.chars().any(|c| c.is_control() || "\"/[]:|<>+=;,?*".contains(c)) {
        bail!("'{name}' is not a valid user or group name.");
    }
    Ok(())
}

/// Resolve to the canonical DOMAIN\name, so a typo fails here with a clear message.
fn resolve(name: &str) -> Result<String> {
    let n = HSTRING::from(name.trim());
    let (mut sid, mut domain) = ([0u8; SECURITY_MAX_SID_SIZE as usize], [0u16; 256]);
    let (mut slen, mut dlen) = (SECURITY_MAX_SID_SIZE, domain.len() as u32);
    let mut use_ = SID_NAME_USE::default();
    // SAFETY: buffers and lengths describe live locals.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            &n,
            Some(PSID(sid.as_mut_ptr().cast())),
            &mut slen,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut dlen,
            &mut use_,
        )
    }
    .with_context(|| format!("No user or group named '{}' was found", name.trim()))?;
    let account = name.trim().rsplit(['\\']).next().unwrap_or(name).split('@').next().unwrap_or(name);
    let domain = String::from_utf16_lossy(&domain[..dlen as usize]);
    Ok(if domain.is_empty() { account.to_string() } else { format!("{domain}\\{account}") })
}

fn change_member(name: &str, add: bool) -> Result<Vec<String>> {
    check_account_name(name)?;
    let full = if add { resolve(name)? } else { name.trim().to_string() };
    let group = HSTRING::from(rdp_users_group()?);
    let mut wide: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
    let info = LOCALGROUP_MEMBERS_INFO_3 { lgrmi3_domainandname: PWSTR(wide.as_mut_ptr()) };
    let buf = &info as *const _ as *const u8;
    // SAFETY: one LOCALGROUP_MEMBERS_INFO_3 whose string lives in `wide` for the call.
    let rc = unsafe {
        if add {
            NetLocalGroupAddMembers(PCWSTR::null(), &group, 3, buf, 1)
        } else {
            NetLocalGroupDelMembers(PCWSTR::null(), &group, 3, buf, 1)
        }
    };
    match rc {
        0 => {}
        ERROR_MEMBER_IN_ALIAS => bail!("{full} is already in the group."),
        ERROR_MEMBER_NOT_IN_ALIAS => bail!("{full} is not in the group."),
        ERROR_NO_SUCH_MEMBER => bail!("No user or group named '{full}' was found."),
        rc => net(rc, if add { "Adding to Remote Desktop Users" } else { "Removing from Remote Desktop Users" })?,
    }
    crate::info!("{} {full} {} Remote Desktop Users", if add { "Added" } else { "Removed" }, if add { "to" } else { "from" });
    rdp_users()
}

pub fn add_rdp_user(name: &str) -> Result<Vec<String>> {
    change_member(name, true)
}

pub fn remove_rdp_user(name: &str) -> Result<Vec<String>> {
    change_member(name, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockout_rules() {
        let ok = |t, d, w| check_lockout(&LockoutPolicy { threshold: t, duration_min: d, window_min: w }).is_ok();
        assert!(ok(0, 0, 0));
        assert!(ok(5, 15, 15));
        assert!(ok(5, 0, 30)); // until unlocked
        assert!(!ok(5, 10, 15)); // duration shorter than the window
        assert!(!ok(5, 15, 0));
        assert!(!ok(1000, 15, 15));
    }

    #[test]
    fn account_names() {
        for good in ["alice", "CORP\\alice", "alice@corp.local", "Remote Users"] {
            assert!(check_account_name(good).is_ok(), "{good}");
        }
        for bad in ["", "a,b", "a\"b", "x*", "a\nb"] {
            assert!(check_account_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn reads_do_not_panic() {
        let _ = lockout();
        let _ = rdp_users();
    }
}
