//! Terminal Services sessions (WTS API) and RDP server configuration (registry).
//! OWNER: sessions agent. Contract below must keep its signatures.

use crate::model::SessionInfo;
use anyhow::Result;

/// All WTS sessions on this machine (console, RDP-Tcp#N, listeners...).
pub fn list() -> Result<Vec<SessionInfo>> {
    todo!()
}

/// Disconnect a session (user stays logged on).
pub fn disconnect(_id: u32) -> Result<()> {
    todo!()
}

/// Log a session off.
pub fn logoff(_id: u32) -> Result<()> {
    todo!()
}

/// fDenyTSConnections == 0 → Remote Desktop enabled. None = unreadable.
pub fn rdp_enabled() -> Option<bool> {
    todo!()
}

/// RDP-Tcp\UserAuthentication == 1 → NLA required. None = unreadable.
pub fn nla_required() -> Option<bool> {
    todo!()
}
