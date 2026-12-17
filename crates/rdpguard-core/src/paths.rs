//! Every on-disk path, under %ProgramData%\RdpGuard.

use std::path::PathBuf;

pub fn root() -> PathBuf {
    let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(base).join("RdpGuard")
}

pub fn logs() -> PathBuf {
    root().join("Logs")
}
pub fn service_dir() -> PathBuf {
    root().join("service")
}
pub fn service_exe() -> PathBuf {
    service_dir().join("rdpguard.exe")
}
pub fn white_list() -> PathBuf {
    root().join("WhiteList.json")
}
pub fn always_on() -> PathBuf {
    root().join("AlwaysOnList.json")
}
pub fn tasks() -> PathBuf {
    root().join("Tasks.json")
}
pub fn settings() -> PathBuf {
    root().join("Settings.json")
}
pub fn scope_state() -> PathBuf {
    root().join("scope-state.json")
}
pub fn bans() -> PathBuf {
    root().join("Bans.json")
}

/// Lock the data root to SYSTEM + Administrators and drop the inherited %ProgramData% ACL (which lets
/// any user create files there). These files drive the firewall, and the service exe lives here.
pub fn harden_root_acl() -> anyhow::Result<()> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetFileSecurityW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR,
    };

    let root = root();
    std::fs::create_dir_all(&root)?;
    // Owner Administrators; protected DACL; full control for SYSTEM and Administrators, inherited.
    let sddl = HSTRING::from("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid SDDL string; `sd` receives a LocalAlloc'd descriptor freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None)?;
        let r = SetFileSecurityW(
            PCWSTR(HSTRING::from(root.as_os_str()).as_ptr()),
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            sd,
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        r.ok()?;
    }
    Ok(())
}
