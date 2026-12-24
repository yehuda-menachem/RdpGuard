//! The Windows service (`rdpguard.exe --service`, LocalSystem): the task scheduler, the pipe server,
//! brute-force protection, the session monitor and the Telegram bot. Plus install / uninstall.

use crate::ipc::{Request, Response};
use crate::model::*;
use crate::{bruteforce, firewall, sessions, store, telegram, validate};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{Duration as CDuration, Utc};
use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept, ServiceErrorControl,
    ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState,
    ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

static STOP: AtomicBool = AtomicBool::new(false);

fn stopping() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Sleep in small steps so a stop request is honoured quickly.
fn nap(d: Duration) {
    let end = std::time::Instant::now() + d;
    while !stopping() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
    }
}

// =============================================================== service entry

windows_service::define_windows_service!(ffi_service_main, service_main);

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ServiceStatus {
    NotInstalled,
    Stopped,
    Running,
    Other(String),
}

/// Entry for `rdpguard.exe --service`. Run from a console instead of the SCM, it runs in the
/// foreground until the window is closed (handy for debugging).
pub fn run() -> i32 {
    match windows_service::service_dispatcher::start(crate::SERVICE_NAME, ffi_service_main) {
        Ok(()) => 0,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(1063) => {
            // ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: not started by the SCM → console mode.
            eprintln!("RdpGuard service running in console mode. Close the window to stop.");
            serve();
            0
        }
        Err(e) => {
            crate::error!("Service dispatcher failed: {e}");
            1
        }
    }
}

fn service_main(_args: Vec<OsString>) {
    let handler = |ctrl| match ctrl {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            STOP.store(true, Ordering::SeqCst);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(status) = service_control_handler::register(crate::SERVICE_NAME, handler) else { return };
    let set = |state, accept| {
        let _ = status.set_service_status(windows_service::service::ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accept,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::from_secs(10),
            process_id: None,
        });
    };
    set(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN);
    serve();
    set(ServiceState::Stopped, ServiceControlAccept::empty());
}

/// Runs until STOP is set.
fn serve() {
    if let Err(e) = crate::paths::harden_root_acl() {
        crate::warn!("Failed to harden data directory ACL: {e}");
    }
    crate::info!("Service starting (v{})", crate::VERSION);
    for name in legacy_services() {
        crate::warn!("Legacy service {name} is installed: it rewrites the same RDP firewall rules. Remove it from the RdpGuard UI.");
    }

    let dispatch: telegram::Dispatch = Arc::new(handle);
    std::thread::spawn(pipe_server);
    telegram::spawn(dispatch);
    std::thread::spawn(bruteforce_loop);
    std::thread::spawn(session_monitor);

    restore_on_startup();
    let mut guard = RuleGuard::default();
    while !stopping() {
        if let Err(e) = crate::rdpconfig::revert_if_expired() {
            crate::error!("{e:#}");
        }
        let ok = match tick() {
            Ok(()) => true,
            Err(e) => {
                crate::error!("Worker: {e:#}");
                false
            }
        };
        // Only after a clean tick: an overdue leg means the persisted scope is already stale.
        if ok {
            guard.check();
        }
        // Back off harder on failure (e.g. no RDP rule) so a persistent error can't flood the log.
        nap(Duration::from_secs(if ok { 1 } else { 30 }));
    }

    crate::info!("Service stopping");
    match firewall::revert_for_shutdown() {
        Ok(true) => crate::info!("Reverted RDP to the safe scope on stop"),
        Ok(false) => crate::info!("No RDP scope was applied yet; the firewall rules are left as they are"),
        Err(e) => crate::error!("Failed to revert RDP to safe scope on stop: {e:#}"),
    }
}

/// Watches for RDP rule changes made outside RdpGuard and undoes them.
#[derive(Default)]
struct RuleGuard {
    checked: Option<std::time::Instant>,
    alerted: Option<std::time::Instant>,
    last_err: String,
}

impl RuleGuard {
    const EVERY: Duration = Duration::from_secs(30);
    /// Another tool may keep rewriting the rules; one alert per period is enough.
    const ALERT_EVERY: Duration = Duration::from_secs(600);

    fn check(&mut self) {
        if self.checked.is_some_and(|t| t.elapsed() < Self::EVERY) {
            return;
        }
        self.checked = Some(std::time::Instant::now());
        // Both run whatever the other one says; the first error is reported.
        let ssh = crate::sshd::sync();
        let rdp = firewall::enforce();
        // Before the errors: an SSH problem must not hide a change of the RDP rules.
        if matches!(rdp, Ok(true)) {
            crate::warn!("The RDP firewall rules were changed outside RdpGuard; the current scope was put back");
            if self.alerted.is_none_or(|t| t.elapsed() >= Self::ALERT_EVERY) {
                self.alerted = Some(std::time::Instant::now());
                telegram::alert("RdpGuard: the RDP firewall rules were changed outside RdpGuard and have been restored");
            }
        }
        match rdp.and(ssh) {
            Ok(()) => self.last_err.clear(),
            Err(e) => {
                let msg = format!("{e:#}");
                if msg != self.last_err {
                    crate::error!("Enforcing the firewall rules failed (retrying every {}s): {msg}", Self::EVERY.as_secs());
                    self.last_err = msg;
                }
            }
        }
    }
}

// =============================================================== scheduler

// Serializes task execution between the worker loop and request handlers that run a tick.
static TICK: Mutex<()> = Mutex::new(());

/// Execute the newest chain's pending leg if it is due.
fn tick() -> Result<()> {
    let _g = TICK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(first) = store::first_task() else { return Ok(()) };
    let Some(leg) = first.pending_leg() else { return Ok(()) };
    if leg.date > Utc::now() {
        return Ok(());
    }
    let action = if leg.is_revert_to_default { store::settings().default_state } else { leg.action };
    // On failure the leg stays queued and is retried after the backoff.
    firewall::apply(action).with_context(|| format!("executing task {} ({action:?})", leg.id))?;
    store::mark_executed(&leg.id)?;
    crate::info!("Executed task {}: {action:?}", leg.id);
    telegram::alert(&format!("RdpGuard: RDP scope → {}", action.short_name()));
    Ok(())
}

/// Re-establish the right scope at start: re-open an in-progress window (the stop fail-safe narrowed
/// it), leave any other pending leg to the loop (never restore a stale scope), else restore the
/// persisted steady scope.
fn restore_on_startup() {
    let first = store::first_task();
    let result = match &first {
        Some(t) if t.is_window_open(Utc::now()) => {
            crate::info!("Restoring in-progress access window: {:?}", t.action);
            firewall::apply(t.action).map(|_| ())
        }
        Some(t) if t.has_pending() => Ok(()),
        _ => firewall::restore_persisted().map(|applied| {
            if applied {
                crate::info!("Restored persisted RDP scope");
            }
        }),
    };
    if let Err(e) = result {
        crate::error!("Failed to restore RDP scope on startup: {e:#}");
    }
}

// =============================================================== request handling

/// The one request handler, shared by the pipe server and the Telegram bot.
pub fn handle(req: Request) -> Response {
    match handle_inner(req) {
        Ok(r) => r,
        Err(e) => Response::Error(format!("{e:#}")),
    }
}

// Serializes task-mutating requests (pipe and Telegram may race) so check-then-add stays atomic.
static TASKS: Mutex<()> = Mutex::new(());

fn handle_inner(req: Request) -> Result<Response> {
    // Applying the default checks "no open window" first, so it must not interleave with Open.
    let _g = matches!(
        req,
        Request::Open { .. }
            | Request::SkipCountdown
            | Request::CancelTask { .. }
            | Request::Lockdown
            | Request::ApplyDefaultNow
            | Request::SetSettings(_)
    )
        .then(|| TASKS.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(match req {
        Request::Status => Response::Status(status()),
        Request::Open { scope, minutes, start } => {
            open(scope, minutes, start)?;
            Response::Ok
        }
        Request::SkipCountdown => {
            skip_countdown()?;
            Response::Ok
        }
        Request::CancelTask { id } => {
            // Cancelling a window whose open leg already ran would leave RDP open with no revert.
            if store::first_task().is_some_and(|t| t.id == id && t.state == TaskState::Executed) {
                bail!("This access window is already open; use \"apply end state now\" to close it.");
            }
            store::cancel_task(&id)?;
            Response::Ok
        }
        Request::Lockdown => {
            // Keep the worker out: a leg it is just executing would lift the lockdown.
            let _t = TICK.lock().unwrap_or_else(|e| e.into_inner());
            // Lock first and whatever happens to the task file; cancel even if a rule refused.
            let locked = firewall::lockdown();
            let canceled = store::cancel_all();
            telegram::alert(match &locked {
                Ok(_) => "RdpGuard: EMERGENCY LOCKDOWN — all RDP rules disabled",
                Err(_) => "RdpGuard: EMERGENCY LOCKDOWN is NOT complete — some RDP rules may still be open; retrying",
            });
            locked.context("The lockdown is not complete; the service keeps retrying")?;
            canceled.context("RDP is locked down, but the scheduled tasks could not be canceled")?;
            Response::Ok
        }
        Request::ApplyDefaultNow => Response::ApplyDefault(apply_default_now()?),
        Request::GetLists => Response::Lists { white_list: store::white_list(), always_on: store::always_on() },
        Request::SetWhiteList(list) => {
            check_addresses(&list, &store::white_list())?;
            store::set_white_list(&list)?;
            reapply();
            Response::Ok
        }
        Request::SetAlwaysOn(list) => {
            check_addresses(&list, &store::always_on())?;
            store::set_always_on(&list)?;
            reapply();
            Response::Ok
        }
        Request::GetSettings => Response::Settings(store::settings()),
        Request::SetSettings(s) => match set_settings(s)? {
            Some(outcome) => Response::ApplyDefault(outcome),
            None => Response::Ok,
        },
        Request::Diagnostics => Response::Diagnostics(diagnostics()),
        Request::Sessions => Response::Sessions(sessions::list()?),
        Request::History => Response::History(crate::history::list()?),
        Request::Kick { id, logoff } => {
            if logoff {
                sessions::logoff(id)?;
            } else {
                sessions::disconnect(id)?;
            }
            crate::info!("Session {id} {}", if logoff { "logged off" } else { "disconnected" });
            Response::Ok
        }
        Request::Bans => Response::Bans(store::bans()),
        Request::Ban { ip } => {
            ban(&ip, "manual", 0, None)?;
            Response::Ok
        }
        Request::Unban { ip } => {
            unban(&ip)?;
            Response::Ok
        }
        Request::Logs { lines } => Response::Logs(crate::log::tail(lines.min(2000))),
        Request::RdpConfig => Response::RdpConfig(crate::rdpconfig::view()),
        Request::SetRdpConfig(c) => Response::RdpConfig(crate::rdpconfig::set(c)?),
        Request::RdpExtras => Response::RdpExtras(crate::rdpextras::view()),
        Request::SetRdpExtras(e) => Response::RdpExtras(crate::rdpextras::set(e)?),
        Request::Lockout => Response::Lockout(crate::accounts::lockout()?),
        Request::SetLockout(p) => Response::Lockout(crate::accounts::set_lockout(p)?),
        Request::RdpUsers => Response::RdpUsers(crate::accounts::rdp_users()?),
        Request::AddRdpUser { name } => Response::RdpUsers(crate::accounts::add_rdp_user(&name)?),
        Request::RemoveRdpUser { name } => Response::RdpUsers(crate::accounts::remove_rdp_user(&name)?),
        Request::SendMessage { id, text } => {
            let ids: Vec<u32> = match id {
                Some(id) => vec![id],
                None => sessions::list()?.into_iter().filter(|s| !s.user.is_empty()).map(|s| s.id).collect(),
            };
            if ids.is_empty() {
                bail!("No signed-in sessions to send to.");
            }
            for id in ids {
                sessions::send_message(id, &text)?;
            }
            Response::Ok
        }
        Request::RestartRdp => {
            restart_rdp_service()?;
            Response::Ok
        }
        Request::Licensing => Response::Licensing(crate::rdpextras::licensing()),
        Request::RemoteAccess => Response::RemoteAccess(crate::sshd::view()),
        Request::SetRemoteAccess(on) => Response::RemoteAccess(crate::sshd::set(on)?),
        Request::ConfirmRdpConfig => {
            if !crate::rdpconfig::confirm()? {
                bail!("No RDP settings change is waiting for confirmation.");
            }
            Response::Ok
        }
    })
}

fn status() -> Status {
    let (rdp, error) = match firewall::state() {
        Ok(s) => (s, None),
        Err(e) => (RdpState::default(), Some(format!("{e:#}"))),
    };
    let lockdown = firewall::is_lockdown();
    let error = error.or_else(|| {
        (lockdown && rdp.is_role_active != Some(false))
            .then(|| "The lockdown is not complete: some RDP rules are still enabled. Retrying.".into())
    });
    let now = Utc::now();
    Status {
        version: crate::VERSION.into(),
        task: store::first_task(),
        rdp,
        lockdown,
        default_scope: store::settings().default_state,
        active_bans: store::bans().iter().filter(|b| b.until.is_none_or(|u| u > now)).count(),
        error,
        rdp_pending_until: store::rdp_pending().map(|p| p.deadline),
    }
}

const MAX_WINDOW_MINUTES: u32 = 366 * 24 * 60;

/// Schedule "open `scope` at start (or now) for `minutes`, then revert to the default".
fn open(scope: Scope, minutes: u32, start: Option<chrono::DateTime<Utc>>) -> Result<()> {
    if minutes < 1 {
        bail!("The minimum window is 1 minute.");
    }
    if minutes > MAX_WINDOW_MINUTES {
        bail!("The maximum window is one year.");
    }
    let now = Utc::now();
    if start.is_some_and(|s| s < now - CDuration::minutes(1)) {
        bail!("The start time is in the past.");
    }
    if scope == Scope::WhiteList && !store::white_list().iter().any(|c| validate::is_valid_ipv4(&c.address)) {
        bail!("The whitelist is empty — add an address first.");
    }
    if store::first_task().is_some_and(|t| t.has_pending()) {
        bail!("An access window is already active or scheduled. Close or cancel it first.");
    }
    let begin = start.unwrap_or(now).max(now);
    let mut task = RdpTask::new(begin, scope);
    let mut revert = RdpTask::new(begin + CDuration::minutes(minutes.into()), store::settings().default_state);
    revert.is_revert_to_default = true;
    task.next_task = Some(Box::new(revert));
    store::add_task(task)?;
    crate::info!("Access window scheduled: {scope:?} for {minutes} min from {begin}");
    tick()
}

/// Cancel the current chain and apply its END scope now (the revert leg, or the leg itself if it has
/// no follow-up). Divergence from the original, which applied the OPEN scope for a not-yet-started
/// window and so left RDP open with no revert.
fn skip_countdown() -> Result<()> {
    let first = store::first_task().filter(|t| t.has_pending()).ok_or_else(|| anyhow!("No active or scheduled task."))?;
    let end = first.next_task.as_deref().unwrap_or(&first);
    let mut now_task = RdpTask::new(Utc::now(), end.action);
    now_task.is_revert_to_default = end.is_revert_to_default;
    store::cancel_task(&first.id)?;
    store::add_task(now_task)?;
    tick()
}

fn apply_default_now() -> Result<ApplyDefaultOutcome> {
    if firewall::is_lockdown() {
        return Ok(ApplyDefaultOutcome::DeferredLockdown);
    }
    if store::first_task().is_some_and(|t| t.is_window_open(Utc::now())) {
        return Ok(ApplyDefaultOutcome::DeferredActiveWindow);
    }
    Ok(if firewall::apply_unless_lockdown(store::settings().default_state)? {
        ApplyDefaultOutcome::Applied
    } else {
        ApplyDefaultOutcome::DeferredLockdown
    })
}

/// An invalid address that is already `stored` (an import, a hand-edited file) passes: the firewall
/// layer skips it, and it must not block adding or removing another one.
fn check_addresses(list: &[Client], stored: &[Client]) -> Result<()> {
    let bad: Vec<&str> = list
        .iter()
        .map(|c| c.address.as_str())
        .filter(|a| !validate::is_valid_ipv4(a) && !stored.iter().any(|s| s.address.trim() == a.trim()))
        .collect();
    if !bad.is_empty() {
        bail!("Invalid IPv4 address(es): {}", bad.join(", "));
    }
    Ok(())
}

/// Make a list / range edit take effect on the live rule right away.
fn reapply() {
    if let Err(e) = firewall::reapply_current() {
        crate::warn!("Failed to re-apply scope after an edit: {e:#}");
    }
}

/// Save settings. A changed default scope is applied at once (with the usual lockdown / open-window
/// deferrals), as in RdpWatcher: saving "Closed" must not leave RDP open until the next window.
fn set_settings(mut s: Settings) -> Result<Option<ApplyDefaultOutcome>> {
    s.local_network_range = s.local_network_range.trim().to_string();
    if !matches!(s.language.as_str(), "he" | "en") {
        s.language = "he".into();
    }
    let old = store::settings();
    let new_range = old.local_network_range.trim() != s.local_network_range;
    // A bad range already on disk is ignored (`store::local_range`); it must not block other settings.
    if new_range && !validate::is_valid_local_range(&s.local_network_range) {
        bail!("Invalid local network range: {}", s.local_network_range);
    }
    if new_range && store::remote_access() {
        crate::sshd::home_bounds(&s.local_network_range)?;
    }
    store::set_settings(&s)?;
    if new_range {
        reapply();
        if let Err(e) = crate::sshd::sync() {
            crate::warn!("{e:#}");
        }
    }
    if s.brute_force.enabled && !old.brute_force.enabled {
        if let Err(e) = bruteforce::ensure_failure_auditing() {
            crate::warn!("Could not enable logon-failure auditing: {e:#}");
        }
    }
    if old.default_state != s.default_state {
        let outcome = apply_default_now()?;
        crate::info!("Default scope changed to {:?}: {outcome:?}", s.default_state);
        return Ok(Some(outcome));
    }
    Ok(None)
}

fn diagnostics() -> Diagnostics {
    let mut d = Diagnostics {
        persisted_scope: store::scope_state(),
        local_range: store::local_range(),
        rdp_enabled: sessions::rdp_enabled(),
        nla_required: sessions::nla_required(),
        ..Default::default()
    };
    match firewall::rules_info() {
        Ok((state, rules)) => {
            if rules.is_empty() {
                d.error = Some("No inbound RDP firewall rule matched.".into());
            }
            d.state = state;
            d.rules = rules;
        }
        Err(e) => d.error = Some(format!("{e:#}")),
    }
    let port = if d.state.port == 0 { crate::DEFAULT_RDP_PORT } else { d.state.port };
    d.port_listening =
        std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(1))
            .is_ok();
    d
}

// =============================================================== bans

// Serializes ban-list read-modify-write + block-rule sync.
static BANS: Mutex<()> = Mutex::new(());

/// Upper bound on bans. One firewall rule carries them all, and Windows refuses a RemoteAddresses
/// list past a few thousand entries, which would leave every new ban unapplied during a botnet run.
const MAX_BANS: usize = 1000;

/// Drop the oldest temporary bans until at most `max` remain. Permanent (manual) bans are kept.
/// Returns how many were dropped.
fn trim_bans(bans: &mut Vec<Ban>, max: usize) -> usize {
    let mut dropped = 0;
    while bans.len() > max {
        let Some(oldest) = bans.iter().enumerate().filter(|(_, b)| b.until.is_some()).min_by_key(|(_, b)| b.banned_at).map(|(i, _)| i)
        else {
            break;
        };
        bans.remove(oldest);
        dropped += 1;
    }
    dropped
}

fn is_protected(ip: &str) -> bool {
    validate::is_local_ip(ip) || store::white_list().iter().chain(store::always_on().iter()).any(|c| c.address.trim() == ip)
}

fn ban(ip: &str, reason: &str, failures: u32, minutes: Option<u32>) -> Result<()> {
    let target = validate::ban_target(ip).ok_or_else(|| anyhow!("Invalid IP address: {}", ip.trim()))?;
    let ip = target.as_str();
    if is_protected(ip) {
        bail!("{ip} is local or in a trusted list; not banning it.");
    }
    let _g = BANS.lock().unwrap_or_else(|e| e.into_inner());
    let mut bans = store::bans_checked()?;
    bans.retain(|b| b.ip != ip);
    let now = Utc::now();
    let until = minutes.filter(|m| *m > 0).map(|m| now + CDuration::minutes(m.into()));
    bans.push(Ban { ip: ip.into(), reason: reason.into(), banned_at: now, until, failures });
    let dropped = trim_bans(&mut bans, MAX_BANS);
    if dropped > 0 {
        crate::warn!("Ban list is full ({MAX_BANS}); dropped the {dropped} oldest temporary ban(s)");
    }
    store::set_bans(&bans)?;
    sync_block_rule(&bans)?;
    crate::warn!("Banned {ip} ({reason}, until {until:?})");
    if store::settings().telegram.notify_bans {
        telegram::alert(&format!("RdpGuard: banned {ip} — {reason}"));
    }
    Ok(())
}

fn unban(ip: &str) -> Result<()> {
    let _g = BANS.lock().unwrap_or_else(|e| e.into_inner());
    let mut bans = store::bans_checked()?;
    let before = bans.len();
    let target = validate::ban_target(ip).unwrap_or_else(|| ip.trim().into());
    bans.retain(|b| b.ip != target);
    if bans.len() == before {
        bail!("{ip} is not banned.");
    }
    store::set_bans(&bans)?;
    sync_block_rule(&bans)?;
    crate::info!("Unbanned {ip}");
    Ok(())
}

/// Drop expired bans; sync the block rule when anything changed (or `force`).
fn expire_bans(force: bool) -> Result<()> {
    let _g = BANS.lock().unwrap_or_else(|e| e.into_inner());
    let mut bans = store::bans_checked()?;
    let now = Utc::now();
    let before = bans.len();
    bans.retain(|b| b.until.is_none_or(|u| u > now));
    if bans.len() != before {
        store::set_bans(&bans)?;
        crate::info!("{} ban(s) expired", before - bans.len());
    }
    if force || bans.len() != before {
        sync_block_rule(&bans)?;
    }
    Ok(())
}

fn sync_block_rule(bans: &[Ban]) -> Result<()> {
    let ips: Vec<String> = bans.iter().map(|b| b.ip.clone()).collect();
    firewall::set_block_list(&ips)
}

fn bruteforce_loop() {
    // None until the "now" cursor is known: scanning from 0 would replay (and ban on) old history.
    let mut cursor: Option<u64> = None;
    let mut tracker = bruteforce::Tracker::default();
    let mut last_err = String::new();
    let mut synced = false;
    if store::settings().brute_force.enabled {
        if let Err(e) = bruteforce::ensure_failure_auditing() {
            crate::warn!("Could not enable logon-failure auditing: {e:#}");
        }
    }
    while !stopping() {
        match expire_bans(!synced) {
            Ok(()) => synced = true,
            Err(e) => crate::warn!("Ban expiry/sync failed: {e:#}"),
        }
        let cfg = store::settings().brute_force;
        if cursor.is_none() || !cfg.enabled {
            // While disabled, keep the cursor at "now" so enabling it later doesn't replay old events.
            match bruteforce::latest_record_id() {
                Ok(id) => cursor = Some(id),
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg != last_err {
                        crate::warn!("Reading the Security log: {msg}");
                        last_err = msg;
                    }
                }
            }
        } else if let Some(last_id) = cursor.as_mut() {
            match bruteforce::read_failed_logons_since(*last_id) {
                Ok((events, newest)) => {
                    last_err.clear();
                    *last_id = newest;
                    for ev in events {
                        if is_protected(&ev.ip) || store::bans().iter().any(|b| b.ip == ev.ip) {
                            continue;
                        }
                        if let Some(n) = tracker.record(&ev.ip, ev.time, &cfg) {
                            let reason = format!("{n} failed logons in {} min (last user: {})", cfg.window_minutes, ev.user);
                            if let Err(e) = ban(&ev.ip, &reason, n, Some(cfg.ban_minutes)) {
                                crate::warn!("Ban of {} failed: {e:#}", ev.ip);
                            }
                        }
                    }
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg != last_err {
                        crate::warn!("Reading failed logons: {msg}");
                        last_err = msg;
                    }
                }
            }
        }
        nap(Duration::from_secs(10));
    }
}

// =============================================================== session monitor

fn session_monitor() {
    let mut seen: Vec<(u32, String)> = Vec::new();
    let mut first = true;
    while !stopping() {
        if let Ok(list) = sessions::list() {
            let active: Vec<SessionInfo> = list
                .into_iter()
                .filter(|s| s.state == "Active" && !s.user.is_empty() && s.win_station.starts_with("RDP"))
                .collect();
            for s in &active {
                if !first && !seen.iter().any(|(i, u)| *i == s.id && *u == s.user) {
                    crate::info!("RDP session connected: #{} {} from {}", s.id, s.user, s.client_address);
                    if store::settings().telegram.notify_sessions {
                        telegram::alert(&format!(
                            "RdpGuard: RDP session connected — {} from {} (session {})",
                            s.user, s.client_address, s.id
                        ));
                    }
                }
            }
            seen = active.into_iter().map(|s| (s.id, s.user)).collect();
            first = false;
        }
        nap(Duration::from_secs(5));
    }
}

// =============================================================== named pipe server

fn pipe_server() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::windows::io::FromRawHandle;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    // Only LocalSystem and Administrators — a broader ACL would let any user drive a SYSTEM service.
    // The descriptor is intentionally never freed: it lives as long as the process.
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid SDDL string and out-pointer.
    if let Err(e) = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from("D:P(A;;GA;;;SY)(A;;GA;;;BA)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    } {
        crate::error!("Pipe security descriptor: {e}");
        return;
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let name = HSTRING::from(crate::ipc::PIPE_NAME);
    let mut first = true;
    while !stopping() {
        // FIRST_PIPE_INSTANCE on the first instance: fail loudly if someone squats on our pipe name.
        let flags = if first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
        // SAFETY: valid name and security attributes that outlive the call.
        let h = unsafe {
            CreateNamedPipeW(
                &name,
                flags,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                Some(&sa),
            )
        };
        if h.is_invalid() {
            crate::error!("CreateNamedPipe failed: {}", windows::core::Error::from_thread());
            nap(Duration::from_secs(2));
            continue;
        }
        first = false;
        // SAFETY: `h` is a fresh, valid pipe handle. A client that connected first reports
        // ERROR_PIPE_CONNECTED, which is success.
        let connected = unsafe { ConnectNamedPipe(h, None) }
            .or_else(|e| if e.code() == ERROR_PIPE_CONNECTED.to_hresult() { Ok(()) } else { Err(e) });
        // SAFETY: we own `h`; File closes it on drop.
        let file = unsafe { std::fs::File::from_raw_handle(h.0) };
        if connected.is_err() {
            continue;
        }
        std::thread::spawn(move || {
            let mut line = String::new();
            // Cap one request at 1 MiB so a client can't make us buffer unbounded input.
            let read = BufReader::new((&file).take(1 << 20)).read_line(&mut line);
            if read.is_err() || line.trim().is_empty() {
                return;
            }
            let resp = match serde_json::from_str::<Request>(&line) {
                Ok(req) => handle(req),
                Err(e) => Response::Error(format!("Malformed request: {e}")),
            };
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                let _ = (&file).write_all(out.as_bytes());
                let _ = (&file).flush();
            }
        });
    }
}

// =============================================================== install / control

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
        .context("Cannot open the Service Control Manager (run as Administrator)")
}

pub fn query() -> ServiceStatus {
    state_of(crate::SERVICE_NAME)
}

pub(crate) fn state_of(name: &str) -> ServiceStatus {
    let status = manager(ServiceManagerAccess::CONNECT)
        .and_then(|m| Ok(m.open_service(name, ServiceAccess::QUERY_STATUS)?))
        .and_then(|s| Ok(s.query_status()?));
    match status {
        Ok(s) => match s.current_state {
            ServiceState::Running => ServiceStatus::Running,
            ServiceState::Stopped => ServiceStatus::Stopped,
            other => ServiceStatus::Other(format!("{other:?}")),
        },
        Err(_) => ServiceStatus::NotInstalled,
    }
}

/// The running service's process id; clients use it to verify who serves the pipe.
pub fn process_id() -> Option<u32> {
    let m = manager(ServiceManagerAccess::CONNECT).ok()?;
    m.open_service(crate::SERVICE_NAME, ServiceAccess::QUERY_STATUS).ok()?.query_status().ok()?.process_id
}

fn wait_for(service: &windows_service::service::Service, state: ServiceState) -> Result<()> {
    for _ in 0..60 {
        if service.query_status()?.current_state == state {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("Timed out waiting for the service to reach {state:?}")
}

pub fn start() -> Result<()> {
    let s = manager(ServiceManagerAccess::CONNECT)?
        .open_service(crate::SERVICE_NAME, ServiceAccess::START | ServiceAccess::QUERY_STATUS)?;
    if s.query_status()?.current_state != ServiceState::Running {
        s.start::<&str>(&[])?;
        wait_for(&s, ServiceState::Running)?;
    }
    Ok(())
}

/// Restart Remote Desktop Services (TermService) so a new listener port takes effect. Its
/// dependent UmRdpService is stopped first and started again after. Current RDP connections drop;
/// their sessions stay and can be reconnected.
pub fn restart_rdp_service() -> Result<()> {
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP;
    let term = mgr.open_service("TermService", access).context("opening Remote Desktop Services (TermService)")?;
    let um = mgr.open_service("UmRdpService", access).ok();
    let um_was_running = um.as_ref().is_some_and(|s| s.query_status().is_ok_and(|q| q.current_state == ServiceState::Running));
    for s in um.iter().chain(std::iter::once(&term)) {
        if s.query_status()?.current_state != ServiceState::Stopped {
            s.stop().context("stopping Remote Desktop Services")?;
            wait_for(s, ServiceState::Stopped)?;
        }
    }
    term.start::<&str>(&[]).context("starting Remote Desktop Services")?;
    wait_for(&term, ServiceState::Running)?;
    if let (Some(um), true) = (&um, um_was_running) {
        if let Err(e) = um.start::<&str>(&[]) {
            crate::warn!("UmRdpService did not start again: {e}");
        }
    }
    crate::info!("Remote Desktop Services restarted");
    Ok(())
}

pub fn stop() -> Result<()> {
    let s = manager(ServiceManagerAccess::CONNECT)?
        .open_service(crate::SERVICE_NAME, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)?;
    if s.query_status()?.current_state != ServiceState::Stopped {
        s.stop()?;
        wait_for(&s, ServiceState::Stopped)?;
    }
    Ok(())
}

/// Copy this exe to %ProgramData%\RdpGuard\service, register it as an auto-start LocalSystem service
/// with crash recovery, and start it. Updates the binary and config when already installed.
pub fn install() -> Result<()> {
    if let Err(e) = crate::paths::harden_root_acl() {
        crate::warn!("Failed to harden data directory ACL: {e}");
    }
    let mgr = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let exe = crate::paths::service_exe();
    let info = ServiceInfo {
        name: crate::SERVICE_NAME.into(),
        display_name: crate::SERVICE_DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.clone(),
        launch_arguments: vec![crate::SERVICE_ARG.into()],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let access = ServiceAccess::QUERY_STATUS
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::DELETE;
    let existing = mgr.open_service(crate::SERVICE_NAME, access).ok();
    if let Some(s) = &existing {
        if s.query_status()?.current_state != ServiceState::Stopped {
            s.stop()?;
            wait_for(s, ServiceState::Stopped)?;
        }
    }
    let me = std::env::current_exe()?;
    if me != exe {
        std::fs::create_dir_all(crate::paths::service_dir())?;
        // The SCM reports Stopped a moment before the process lets go of its exe: retry briefly.
        let mut attempt = 0;
        while let Err(e) = std::fs::copy(&me, &exe) {
            attempt += 1;
            if attempt >= 10 {
                return Err(anyhow::Error::new(e).context(format!("copying the service binary to {}", exe.display())));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    let service = match existing {
        Some(s) => {
            s.change_config(&info)?;
            s
        }
        None => mgr.create_service(&info, access)?,
    };
    service.set_description("Time-windowed RDP access control, brute-force protection and Telegram control.")?;
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![
            ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(5) },
            ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(5) },
            ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(60) },
        ]),
    })?;
    service.set_failure_actions_on_non_crash_failures(true)?;
    service.start::<&str>(&[])?;
    wait_for(&service, ServiceState::Running)?;
    crate::info!("Service installed and started");
    Ok(())
}

/// Services of RdpGuard's predecessors (RdpWatcher, RdpScopeToggler). Either one running next to
/// RdpGuard rewrites the same RDP firewall rules on its own schedule. Exact names only: other
/// RDP-related services (TermService, UmRdpService, third-party tools) are never matched.
const LEGACY_SERVICES: &[&str] = &["RdpWatcherService", "RdpScopeService"];

/// The legacy services that are installed on this machine.
pub fn legacy_services() -> Vec<String> {
    let Ok(mgr) = manager(ServiceManagerAccess::CONNECT) else { return vec![] };
    LEGACY_SERVICES
        .iter()
        .filter(|n| mgr.open_service(n, ServiceAccess::QUERY_STATUS).is_ok())
        .map(|n| n.to_string())
        .collect()
}

/// Stop and delete one legacy service. Refuses any name not in `LEGACY_SERVICES`.
pub fn remove_legacy(name: &str) -> Result<()> {
    if !LEGACY_SERVICES.contains(&name) {
        bail!("{name} is not a legacy RdpWatcher service; not removing it.");
    }
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    let s = mgr.open_service(name, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)?;
    if s.query_status()?.current_state != ServiceState::Stopped {
        s.stop()?;
        // Deleting a running service only marks it delete-pending until reboot.
        wait_for(&s, ServiceState::Stopped)?;
    }
    s.delete()?;
    crate::warn!("Removed legacy service {name}");
    // Its last firewall write may not match ours: put our current scope back.
    if let Err(e) = firewall::reapply_current() {
        crate::warn!("Re-applying the scope after removing {name} failed: {e:#}");
    }
    Ok(())
}

/// True when an installed service binary exists and differs byte-for-byte from this exe, i.e. the
/// service still runs an older (or other) build after `rdpguard.exe` was replaced.
// ponytail: compares whole files (~13 MB, once per UI start / after an update); a hash if this runs often.
pub fn binary_outdated() -> bool {
    let exe = crate::paths::service_exe();
    let Ok(me) = std::env::current_exe() else { return false };
    if me == exe || !exe.exists() {
        return false;
    }
    match (std::fs::read(&me), std::fs::read(&exe)) {
        (Ok(a), Ok(b)) => a != b,
        _ => false,
    }
}

/// Stop and delete the service and remove the brute-force block rule. User data is kept. The stop
/// narrows RDP to the always-on list (`firewall::revert_for_shutdown`), and it stays that way.
pub fn uninstall() -> Result<()> {
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    let s = mgr.open_service(
        crate::SERVICE_NAME,
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
    )?;
    if s.query_status()?.current_state != ServiceState::Stopped {
        s.stop()?;
        wait_for(&s, ServiceState::Stopped)?;
    }
    s.delete()?;
    if let Err(e) = firewall::set_block_list(&[]) {
        crate::warn!("Could not remove the block rule: {e:#}");
    }
    crate::info!("Service uninstalled");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_bad_address_does_not_block_other_edits() {
        let c = |a: &str| Client { address: a.into(), name: String::new(), is_open: true };
        let stored = [c("10.0.0.0/8")];
        assert!(check_addresses(&[c("10.0.0.0/8"), c("1.2.3.4")], &stored).is_ok());
        assert!(check_addresses(&[c("*")], &stored).is_err());
    }

    fn ban(ip: &str, mins_ago: i64, permanent: bool) -> Ban {
        let at = Utc::now() - CDuration::minutes(mins_ago);
        Ban { ip: ip.into(), reason: String::new(), banned_at: at, until: (!permanent).then(|| at + CDuration::hours(1)), failures: 0 }
    }

    #[test]
    fn trim_drops_oldest_temporary_first() {
        let mut bans = vec![ban("1.1.1.1", 30, false), ban("2.2.2.2", 50, true), ban("3.3.3.3", 40, false), ban("4.4.4.4", 1, false)];
        assert_eq!(trim_bans(&mut bans, 2), 2);
        let ips: Vec<&str> = bans.iter().map(|b| b.ip.as_str()).collect();
        assert_eq!(ips, ["2.2.2.2", "4.4.4.4"]);
        // Only permanent bans left over the limit: kept.
        let mut perm = vec![ban("5.5.5.5", 1, true), ban("6.6.6.6", 2, true)];
        assert_eq!(trim_bans(&mut perm, 1), 0);
        assert_eq!(perm.len(), 2);
    }
}
