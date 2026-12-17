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
    /// Disconnect (logoff=false) or log off (logoff=true) a session.
    Kick { id: u32, logoff: bool },
    Bans,
    Ban { ip: String },
    Unban { ip: String },
    Logs { lines: usize },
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
    Bans(Vec<Ban>),
    Logs(Vec<String>),
}

/// Send one request to the service and wait for its reply.
pub fn call(req: &Request) -> Result<Response> {
    use std::io::{BufRead, BufReader, Write};
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_NAME)
        .context("RdpGuard service is not reachable (is it installed and running? run as Administrator)")?;
    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    pipe.write_all(line.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(&mut pipe).read_line(&mut reply)?;
    if reply.is_empty() {
        bail!("service closed the pipe without replying");
    }
    Ok(serde_json::from_str(&reply)?)
}

/// `call`, turning `Response::Error` into an `Err`.
pub fn call_ok(req: &Request) -> Result<Response> {
    match call(req)? {
        Response::Error(e) => bail!(e),
        r => Ok(r),
    }
}
