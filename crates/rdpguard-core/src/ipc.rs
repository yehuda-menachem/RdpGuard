//! UI/CLI ⇄ service protocol over a local named pipe. One JSON request line → one JSON response line.
//! The pipe ACL admits only LocalSystem + Administrators.

use crate::model::*;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const PIPE_NAME: &str = r"\\.\pipe\RdpGuardPipe";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "args")]
pub enum Request {
    Status,
    /// Open `scope` for `minutes`, starting now or at `start`, then revert to the default.
    Open { scope: Scope, minutes: u32, start: Option<DateTime<Utc>> },
    /// End the current window / scheduled task and apply its end scope now.
    SkipCountdown,
    CancelTask { id: String },
    Lockdown,
    ApplyDefaultNow,
    GetLists,
    SetWhiteList(Vec<Client>),
    SetAlwaysOn(Vec<Client>),
    GetSettings,
    SetSettings(Settings),
    Diagnostics,
    Sessions,
    /// Recent RDP connections, newest first.
    History,
    /// Disconnect (logoff=false) or log off (logoff=true) a session.
    Kick { id: u32, logoff: bool },
    Bans,
    Ban { ip: String },
    Unban { ip: String },
    Logs { lines: usize },
    RdpConfig,
    /// Apply RDP listener settings provisionally; they revert unless confirmed in time.
    SetRdpConfig(crate::rdpconfig::RdpConfig),
    ConfirmRdpConfig,
    RdpExtras,
    SetRdpExtras(crate::rdpextras::RdpExtras),
    Lockout,
    SetLockout(crate::accounts::LockoutPolicy),
    RdpUsers,
    AddRdpUser { name: String },
    RemoveRdpUser { name: String },
    /// Message box in one session, or in every session with a signed-in user (`id: None`).
    SendMessage { id: Option<u32>, text: String },
    /// Restart Remote Desktop Services (drops current connections).
    RestartRdp,
    Licensing,
    /// Remote control of this computer over SSH, from the home network.
    RemoteAccess,
    SetRemoteAccess(bool),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum Response {
    Ok,
    Error(String),
    Status(Status),
    Lists { white_list: Vec<Client>, always_on: Vec<Client> },
    Settings(Settings),
    Diagnostics(Diagnostics),
    ApplyDefault(ApplyDefaultOutcome),
    Sessions(Vec<SessionInfo>),
    History(Vec<Connection>),
    Bans(Vec<Ban>),
    Logs(Vec<String>),
    RdpConfig(crate::rdpconfig::RdpConfigView),
    RdpExtras(crate::rdpextras::RdpExtrasView),
    Lockout(crate::accounts::LockoutPolicy),
    RdpUsers(Vec<String>),
    Licensing(crate::rdpextras::Licensing),
    RemoteAccess(crate::sshd::RemoteAccessView),
}

/// Send one request to the service and wait for its reply.
pub fn call(req: &Request) -> Result<Response> {
    Ok(serde_json::from_str(&exchange(&serde_json::to_string(req)?)?)?)
}

/// `call` on raw JSON lines, for the SSH relay.
pub fn exchange(request: &str) -> Result<String> {
    use std::io::{BufRead, BufReader, Write};
    let mut pipe =
        open_pipe().context("RdpGuard service is not reachable (is it installed and running? run as Administrator)")?;
    verify_server(&pipe)?;
    pipe.write_all(format!("{request}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(&mut pipe).read_line(&mut reply)?;
    if reply.is_empty() {
        bail!("service closed the pipe without replying");
    }
    Ok(reply)
}

/// Open the service pipe. The server listens on one instance at a time, so a client that arrives
/// while another is being handed off gets ERROR_PIPE_BUSY: wait for a free instance and retry,
/// as Windows documents for named pipe clients.
fn open_pipe() -> std::io::Result<std::fs::File> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let open = || std::fs::OpenOptions::new().read(true).write(true).open(PIPE_NAME);
    for _ in 0..10 {
        match open() {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                // SAFETY: a valid NUL-terminated wide string that outlives the call. The result is
                // ignored: on timeout we simply try to open again.
                let _ = unsafe {
                    windows::Win32::System::Pipes::WaitNamedPipeW(&windows::core::HSTRING::from(PIPE_NAME), 1000)
                };
            }
            r => return r,
        }
    }
    open()
}

/// Refuse to talk to a pipe that is not served by the installed RdpGuard service: a process that
/// grabbed the pipe name first could otherwise read requests (incl. the Telegram token in settings).
/// Debug builds skip the check so `--service` can run in a console.
fn verify_server(pipe: &std::fs::File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let mut pid = 0u32;
    // SAFETY: valid pipe handle owned by `pipe` for the duration of the call.
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }?;
    match crate::service::process_id() {
        Some(svc) if svc == pid => Ok(()),
        _ => bail!("The pipe is not served by the RdpGuard service (pid {pid}); refusing to connect."),
    }
}

/// `call`, turning `Response::Error` into an `Err`.
pub fn call_ok(req: &Request) -> Result<Response> {
    match call(req)? {
        Response::Error(e) => bail!(e),
        r => Ok(r),
    }
}
