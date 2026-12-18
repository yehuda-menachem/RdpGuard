//! Small HKLM registry helpers (DWORD and string values).

use anyhow::{Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_DWORD, REG_SZ,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RRF_NOEXPAND,
};

pub fn dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    crate::sessions::read_hklm_dword(key, name)
}

/// REG_SZ or REG_EXPAND_SZ (not expanded). None when missing or unreadable.
pub fn string(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let mut size = 0u32;
    // SAFETY: size probe with a null buffer; key/name are NUL-terminated wide strings.
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, flags, None, None, Some(&mut size)) }.ok().ok()?;
    let mut buf = vec![0u16; (size as usize).div_ceil(2).max(1)];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: `buf` is writable for `size` bytes.
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, flags, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) }
        .ok()
        .ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn set_dword(key: PCWSTR, name: PCWSTR, value: u32) -> Result<()> {
    let bytes = value.to_le_bytes();
    // SAFETY: NUL-terminated key/name; the data pointer covers 4 live bytes.
    unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_DWORD.0, Some(bytes.as_ptr().cast()), 4) }
        .ok()
        .with_context(|| format!("writing registry value {}", name_of(name)))
}

pub fn set_string(key: PCWSTR, name: PCWSTR, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = u32::try_from(wide.len() * 2).context("registry string too long")?;
    // SAFETY: NUL-terminated key/name; the data pointer covers `bytes` live bytes.
    unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, name, REG_SZ.0, Some(wide.as_ptr().cast()), bytes) }
        .ok()
        .with_context(|| format!("writing registry value {}", name_of(name)))
}

/// Delete a value; a missing value (or key) is not an error.
pub fn delete(key: PCWSTR, name: PCWSTR) -> Result<()> {
    // SAFETY: NUL-terminated key/name.
    let rc = unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key, name) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    rc.ok().with_context(|| format!("deleting registry value {}", name_of(name)))
}

fn name_of(p: PCWSTR) -> String {
    // SAFETY: every caller passes a NUL-terminated `w!` literal.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// HKLM\SYSTEM\...\ProductOptions\ProductType: "WinNT" (workstation), "ServerNT", "LanmanNT" (domain controller).
pub fn product_type() -> String {
    string(windows::core::w!(r"SYSTEM\CurrentControlSet\Control\ProductOptions"), windows::core::w!("ProductType"))
        .unwrap_or_default()
}
