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
/// Policy value names RdpGuard itself wrote (so they are not shown as Group Policy).
pub fn owned_policy() -> PathBuf {
    root().join("OwnedPolicy.json")
}
/// `true` while remote control over SSH is on.
pub fn remote_access() -> PathBuf {
    root().join("RemoteAccess.json")
}
pub fn rdp_pending() -> PathBuf {
    root().join("RdpPending.json")
}
/// The server address last used in a connection file made here.
pub fn rdp_file_address() -> PathBuf {
    root().join("RdpFileAddress.txt")
}
pub fn bans() -> PathBuf {
    root().join("Bans.json")
}

/// Lock the data root to SYSTEM + Administrators and drop the inherited %ProgramData% ACL (which lets
/// any user create files there). These files drive the firewall, and the service exe lives here.
/// The whole tree is reset, owner included: a non-admin who created a subfolder (e.g. `service`)
/// before the first install would otherwise still own it and could swap the SYSTEM service binary.
pub fn harden_root_acl() -> anyhow::Result<()> {
    use windows::core::{BOOL, HSTRING};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, ProgressInvokeNever, TreeSetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT, TREE_SEC_INFO_RESET,
    };
    use windows::Win32::Security::{
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, ACL, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    };

    let root = root();
    std::fs::create_dir_all(&root)?;
    // Owner Administrators; protected DACL; full control for SYSTEM and Administrators, inherited.
    let sddl = HSTRING::from("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid SDDL string; `sd` receives a LocalAlloc'd descriptor freed below. The owner SID
    // and DACL pointers point into `sd` and are used only before it is freed.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None)?;
        let result = (|| -> anyhow::Result<()> {
            let (mut owner, mut defaulted) = (PSID::default(), BOOL::default());
            GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted)?;
            let (mut present, mut dacl) = (BOOL::default(), std::ptr::null_mut::<ACL>());
            GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted)?;
            // RESET: every file and folder below gets this owner and only the inherited ACEs.
            TreeSetNamedSecurityInfoW(
                &HSTRING::from(root.as_os_str()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                Some(owner),
                None,
                Some(dacl),
                None,
                TREE_SEC_INFO_RESET,
                None,
                ProgressInvokeNever,
                None,
            )
            .ok()?;
            Ok(())
        })();
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        result?;
    }
    Ok(())
}
