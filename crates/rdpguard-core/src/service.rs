//! Windows service host (worker + pipe server) and service install/uninstall.
//! OWNER: lead. Stub signatures for the UI agent.

use anyhow::Result;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ServiceStatus {
    NotInstalled,
    Stopped,
    Running,
    Other(String),
}

/// Entry for `rdpguard.exe --service` (run by the SCM). Returns the process exit code.
pub fn run() -> i32 {
    todo!()
}

/// Copy this exe to %ProgramData%\RdpGuard\service, register it as an auto-start LocalSystem
/// service with crash recovery, and start it. Re-installs if already present.
pub fn install() -> Result<()> {
    todo!()
}

pub fn uninstall() -> Result<()> {
    todo!()
}

pub fn query() -> ServiceStatus {
    todo!()
}

pub fn start() -> Result<()> {
    todo!()
}

pub fn stop() -> Result<()> {
    todo!()
}
