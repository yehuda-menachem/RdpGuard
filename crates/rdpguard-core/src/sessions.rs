//! Terminal Services sessions (WTS API) and RDP server configuration (registry).
//! OWNER: sessions agent. Contract below must keep its signatures.

use crate::model::SessionInfo;
use anyhow::{Context, Result};
use std::net::{Ipv4Addr, Ipv6Addr};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
use windows::Win32::System::RemoteDesktop::{
    WTSClientAddress, WTSClientName, WTSDisconnectSession, WTSDomainName, WTSEnumerateSessionsW, WTSFreeMemory,
    WTSLogoffSession, WTSQuerySessionInformationW, WTSUserName, WTS_CLIENT_ADDRESS, WTS_CONNECTSTATE_CLASS,
    WTS_CURRENT_SERVER_HANDLE, WTS_INFO_CLASS, WTS_SESSION_INFOW,
};

const TS_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server");
const RDP_TCP_KEY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp");

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;

/// Owns a buffer allocated by the WTS API and frees it with `WTSFreeMemory` on drop.
struct WtsMem(*mut core::ffi::c_void);

impl Drop for WtsMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer was returned by a WTS* allocation call and is freed exactly once here.
            unsafe { WTSFreeMemory(self.0) };
        }
    }
}

/// Reads a NUL-terminated UTF-16 string. Null → empty.
///
/// # Safety
/// `p` must be null or point to a valid NUL-terminated UTF-16 string.
unsafe fn pwstr_to_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// Raw buffer of one WTSQuerySessionInformationW class; None if the query fails.
fn query_raw(id: u32, class: WTS_INFO_CLASS) -> Option<(WtsMem, u32)> {
    let mut buf = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: out-pointers reference live locals; on success `buf` is a WTS allocation that WtsMem takes over.
    unsafe { WTSQuerySessionInformationW(Some(WTS_CURRENT_SERVER_HANDLE), id, class, &mut buf, &mut len) }.ok()?;
    Some((WtsMem(buf.0.cast()), len))
}

fn query_string(id: u32, class: WTS_INFO_CLASS) -> String {
    match query_raw(id, class) {
        // SAFETY: string classes return a NUL-terminated UTF-16 buffer, kept alive by `mem` for this call.
        Some((mem, _)) => unsafe { pwstr_to_string(PWSTR(mem.0.cast())) },
        None => String::new(),
    }
}

fn query_client_address(id: u32) -> String {
    let Some((mem, len)) = query_raw(id, WTSClientAddress) else { return String::new() };
    if mem.0.is_null() || (len as usize) < size_of::<WTS_CLIENT_ADDRESS>() {
        return String::new();
    }
    // SAFETY: the buffer holds at least size_of::<WTS_CLIENT_ADDRESS>() bytes; read_unaligned makes no alignment assumption.
    let addr = unsafe { mem.0.cast::<WTS_CLIENT_ADDRESS>().read_unaligned() };
    format_client_address(&addr)
}

/// WTS_CLIENT_ADDRESS stores the address the way a sockaddr does: two leading (port) bytes, then the address.
fn format_client_address(addr: &WTS_CLIENT_ADDRESS) -> String {
    let b = &addr.Address;
    match addr.AddressFamily {
        AF_INET => Ipv4Addr::new(b[2], b[3], b[4], b[5]).to_string(),
        AF_INET6 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&b[2..18]);
            Ipv6Addr::from(octets).to_string()
        }
        _ => String::new(),
    }
}

fn state_name(state: WTS_CONNECTSTATE_CLASS) -> String {
    match state.0 {
        0 => "Active",
        1 => "Connected",
        2 => "ConnectQuery",
        3 => "Shadow",
        4 => "Disconnected",
        5 => "Idle",
        6 => "Listen",
        7 => "Reset",
        8 => "Down",
        9 => "Init",
        _ => "Unknown",
    }
    .to_string()
}

/// All WTS sessions on this machine (console, RDP-Tcp#N, listeners...).
pub fn list() -> Result<Vec<SessionInfo>> {
    let mut ptr: *mut WTS_SESSION_INFOW = core::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: out-pointers reference live locals; on success `ptr` is a WTS allocation of `count` entries.
    unsafe { WTSEnumerateSessionsW(Some(WTS_CURRENT_SERVER_HANDLE), 0, 1, &mut ptr, &mut count) }
        .context("WTSEnumerateSessionsW failed")?;
    let mem = WtsMem(ptr.cast());
    if ptr.is_null() || count == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: WTSEnumerateSessionsW returned `count` contiguous entries at `ptr`, kept alive by `mem`.
    let entries = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    let sessions = entries
        .iter()
        .map(|e| SessionInfo {
            id: e.SessionId,
            // SAFETY: pWinStationName points into the enumeration buffer, still alive via `mem`.
            win_station: unsafe { pwstr_to_string(e.pWinStationName) },
            user: query_string(e.SessionId, WTSUserName),
            domain: query_string(e.SessionId, WTSDomainName),
            client_name: query_string(e.SessionId, WTSClientName),
            client_address: query_client_address(e.SessionId),
            state: state_name(e.State),
        })
        .collect();
    drop(mem);
    Ok(sessions)
}

/// Disconnect a session (user stays logged on).
pub fn disconnect(id: u32) -> Result<()> {
    // SAFETY: plain FFI call with value arguments.
    unsafe { WTSDisconnectSession(Some(WTS_CURRENT_SERVER_HANDLE), id, true) }
        .with_context(|| format!("WTSDisconnectSession({id}) failed"))
}

/// Log a session off.
pub fn logoff(id: u32) -> Result<()> {
    // SAFETY: plain FFI call with value arguments.
    unsafe { WTSLogoffSession(Some(WTS_CURRENT_SERVER_HANDLE), id, false) }
        .with_context(|| format!("WTSLogoffSession({id}) failed"))
}

pub(crate) fn read_hklm_dword(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: subkey/value are static NUL-terminated wide strings; data/size point to live locals of matching size.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    rc.is_ok().then_some(data)
}

/// Show a message box in session `id` (not waiting for an answer). Text up to 1000 characters.
pub fn send_message(id: u32, text: &str) -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MESSAGEBOX_RESULT};
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 1000 {
        anyhow::bail!("The message must be 1 to 1000 characters.");
    }
    let title: Vec<u16> = "RdpGuard".encode_utf16().collect();
    let body: Vec<u16> = text.encode_utf16().collect();
    let mut response = MESSAGEBOX_RESULT::default();
    // SAFETY: title/body are live UTF-16 buffers; lengths are in bytes as the API expects.
    unsafe {
        windows::Win32::System::RemoteDesktop::WTSSendMessageW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            id,
            windows::core::PCWSTR(title.as_ptr()),
            (title.len() * 2) as u32,
            windows::core::PCWSTR(body.as_ptr()),
            (body.len() * 2) as u32,
            MB_OK | MB_ICONINFORMATION,
            0,
            &mut response,
            false,
        )
    }
    .with_context(|| format!("sending a message to session {id}"))?;
    crate::info!("Sent a message to session {id}");
    Ok(())
}

/// fDenyTSConnections == 0 → Remote Desktop enabled. None = unreadable.
pub fn rdp_enabled() -> Option<bool> {
    read_hklm_dword(TS_KEY, w!("fDenyTSConnections")).map(|v| v == 0)
}

/// RDP-Tcp\UserAuthentication == 1 → NLA required. None = unreadable.
pub fn nla_required() -> Option<bool> {
    read_hklm_dword(RDP_TCP_KEY, w!("UserAuthentication")).map(|v| v == 1)
}

/// RDP-Tcp\PortNumber — the port the RDP listener binds. None = unreadable, 0 or out of range.
pub fn rdp_port() -> Option<u16> {
    read_hklm_dword(RDP_TCP_KEY, w!("PortNumber")).and_then(|v| u16::try_from(v).ok()).filter(|&p| p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_client_address() {
        let mut a = WTS_CLIENT_ADDRESS { AddressFamily: AF_INET, Address: [0; 20] };
        a.Address[2..6].copy_from_slice(&[192, 168, 1, 20]);
        assert_eq!(format_client_address(&a), "192.168.1.20");
    }

    #[test]
    fn unknown_family_is_empty() {
        let a = WTS_CLIENT_ADDRESS { AddressFamily: 0, Address: [0; 20] };
        assert_eq!(format_client_address(&a), "");
    }

    #[test]
    fn state_names() {
        assert_eq!(state_name(WTS_CONNECTSTATE_CLASS(0)), "Active");
        assert_eq!(state_name(WTS_CONNECTSTATE_CLASS(6)), "Listen");
        assert_eq!(state_name(WTS_CONNECTSTATE_CLASS(42)), "Unknown");
    }

    #[test]
    fn list_contains_session_zero() {
        let sessions = list().expect("list sessions");
        assert!(sessions.iter().any(|s| s.id == 0), "{sessions:?}");
    }

    #[test]
    fn registry_reads_do_not_panic() {
        let _ = rdp_enabled();
        let _ = nla_required();
        let _ = rdp_port();
    }
}
