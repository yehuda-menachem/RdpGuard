//! `RDPGUARD_DEMO=1`: the UI talks to this in-memory fake instead of the service. For screenshots and
//! UI work without elevation or a running service. Never touches the system.

use chrono::{Duration, Utc};
use rdpguard_core::ipc::{Request, Response};
use rdpguard_core::model::*;
use rdpguard_core::accounts::LockoutPolicy;
use rdpguard_core::rdpconfig::{Encryption, RdpConfig, RdpConfigView, SecurityLayer};
use rdpguard_core::rdpextras::{Licensing, RdpExtras, RdpExtrasView, ShadowMode};
use std::sync::{LazyLock, Mutex};

pub fn enabled() -> bool {
    std::env::var_os("RDPGUARD_DEMO").is_some()
}

struct Fake {
    task: Option<RdpTask>,
    white: Vec<Client>,
    always: Vec<Client>,
    settings: Settings,
    bans: Vec<Ban>,
    lockdown: bool,
    rdp_config: RdpConfig,
    rdp_pending: Option<chrono::DateTime<Utc>>,
    extras: RdpExtras,
    lockout: LockoutPolicy,
    rdp_users: Vec<String>,
    remote_access: rdpguard_core::sshd::RemoteAccessView,
}

static FAKE: LazyLock<Mutex<Fake>> = LazyLock::new(|| {
    let now = Utc::now();
    let mut open = RdpTask::new(now - Duration::minutes(5), Scope::WhiteList);
    open.state = TaskState::Executed;
    let mut close = RdpTask::new(now + Duration::minutes(42), Scope::CloseRdp);
    close.is_revert_to_default = true;
    open.next_task = Some(Box::new(close));
    let en = std::env::var("RDPGUARD_DEMO_LANG").as_deref() == Ok("en");
    let c = |a: &str, he: &str, name: &str, o: bool| Client { address: a.into(), name: if en { name } else { he }.into(), is_open: o };
    let mut settings = Settings::default();
    settings.telegram.allowed_chat_ids = vec![123456789];
    if en {
        settings.language = "en".into();
    }
    // RDPGUARD_DEMO_STATE=idle|scheduled|lockdown|exposed|noservice starts home in that state (default: an open window).
    let state = std::env::var("RDPGUARD_DEMO_STATE").unwrap_or_default();
    let task = match state.as_str() {
        "idle" | "lockdown" => None,
        "scheduled" => {
            open.state = TaskState::InQueue;
            open.date = now + Duration::minutes(25);
            Some(open)
        }
        "exposed" => {
            open.action = Scope::RemoteSystems;
            Some(open)
        }
        _ => Some(open),
    };
    Mutex::new(Fake {
        task,
        white: vec![c("84.229.10.4", "בית", "Home", false), c("31.154.2.77", "משרד", "Office", false)],
        always: vec![c("10.0.0.5", "שרת גיבוי", "Backup server", true)],
        settings,
        bans: vec![
            Ban {
                ip: "45.143.200.17".into(),
                reason: "7 failed logons in 10 min (last user: administrator)".into(),
                banned_at: now - Duration::minutes(20),
                until: Some(now + Duration::minutes(40)),
                failures: 7,
            },
            Ban { ip: "185.220.101.3".into(), reason: "manual".into(), banned_at: now - Duration::days(1), until: None, failures: 0 },
        ],
        lockdown: state == "lockdown",
        rdp_config: RdpConfig {
            enabled: true,
            port: 3389,
            nla: true,
            security: SecurityLayer::Negotiate,
            encryption: Encryption::ClientCompatible,
        },
        // RDPGUARD_DEMO_PENDING=1 starts with a change waiting for confirmation.
        rdp_pending: std::env::var_os("RDPGUARD_DEMO_PENDING").map(|_| now + Duration::seconds(150)),
        extras: RdpExtras {
            idle_limit_min: Some(60),
            disconnected_limit_min: Some(240),
            session_limit_min: None,
            end_on_limit: false,
            single_session_per_user: true,
            max_connections: None,
            shadow: ShadowMode::ControlWithConsent,
            clipboard: true,
            drives: false,
            printers: true,
            audio: true,
            audio_capture: false,
            com_ports: false,
            pnp: false,
            initial_program: None,
            hide_last_user: true,
            udp: true,
            avc444: false,
            keep_alive_min: Some(1),
        },
        lockout: LockoutPolicy { threshold: 10, duration_min: 15, window_min: 15 },
        rdp_users: vec!["PC\\backup-admin".into(), "PC\\support".into()],
        remote_access: rdpguard_core::sshd::RemoteAccessView {
            enabled: true,
            installed: true,
            running: true,
            port: 22,
            range: rdpguard_core::DEFAULT_LOCAL_RANGE.into(),
            computer: "HOME-SERVER".into(),
            address: Some("192.168.1.10".into()),
            fingerprint: Some("SHA256:2nJ4gHk0QzVb8sYw6uFxPq1mRt5cLd7eAo3iTjN9KvE".into()),
        },
    })
});

pub fn handle(req: Request) -> Result<Response, String> {
    let mut f = FAKE.lock().unwrap_or_else(|e| e.into_inner());
    let scope = f.task.as_ref().filter(|t| t.is_window_open(Utc::now())).map_or(f.settings.default_state, |t| t.action);
    let on = |scopes: &[Scope]| Some(!f.lockdown && (scope == Scope::RemoteSystems || scopes.contains(&scope)));
    let rdp = RdpState {
        is_role_active: Some(!f.lockdown),
        open_for_all: on(&[]),
        open_for_local: on(&[Scope::LocalComputers, Scope::LocalComputersAndWhiteList]),
        open_for_whitelist: on(&[Scope::WhiteList, Scope::LocalComputersAndWhiteList]),
        open_for_local_and_whitelist: on(&[Scope::LocalComputersAndWhiteList]),
        open_for_always_on: Some(!f.lockdown),
        has_whitelist: !f.white.is_empty(),
        has_always_on: !f.always.is_empty(),
        port: 3389,
        port_fallback: false,
    };
    Ok(match req {
        Request::Status => Response::Status(Status {
            version: rdpguard_core::VERSION.into(),
            task: f.task.clone(),
            rdp,
            lockdown: f.lockdown,
            default_scope: f.settings.default_state,
            active_bans: f.bans.len(),
            error: None,
            rdp_pending_until: f.rdp_pending,
        }),
        Request::Open { scope, minutes, start } => {
            if f.task.as_ref().is_some_and(|t| t.has_pending()) {
                return Err("An access window is already active or scheduled. Close or cancel it first.".into());
            }
            let begin = start.unwrap_or_else(Utc::now);
            let mut t = RdpTask::new(begin, scope);
            if start.is_none() {
                t.state = TaskState::Executed;
            }
            let mut r = RdpTask::new(begin + Duration::minutes(minutes.into()), f.settings.default_state);
            r.is_revert_to_default = true;
            t.next_task = Some(Box::new(r));
            f.task = Some(t);
            f.lockdown = false;
            Response::Ok
        }
        Request::SkipCountdown | Request::CancelTask { .. } => {
            f.task = None;
            Response::Ok
        }
        Request::Lockdown => {
            f.task = None;
            f.lockdown = true;
            Response::Ok
        }
        Request::ApplyDefaultNow => Response::ApplyDefault(ApplyDefaultOutcome::Applied),
        Request::GetLists => Response::Lists { white_list: f.white.clone(), always_on: f.always.clone() },
        Request::SetWhiteList(l) => {
            f.white = l;
            Response::Ok
        }
        Request::SetAlwaysOn(l) => {
            f.always = l;
            Response::Ok
        }
        Request::GetSettings => Response::Settings(f.settings.clone()),
        Request::SetSettings(s) => {
            f.settings = s;
            Response::Ok
        }
        Request::Diagnostics => Response::Diagnostics(Diagnostics {
            state: rdp,
            persisted_scope: Some("WhiteList".into()),
            local_range: f.settings.local_network_range.clone(),
            rules: vec![
                RuleInfo {
                    name: "Remote Desktop - User Mode (TCP-In)".into(),
                    enabled: true,
                    protocol: "TCP".into(),
                    local_ports: "3389".into(),
                    remote_addresses: "84.229.10.4/255.255.255.255,10.0.0.5/255.255.255.255,127.0.0.1/255.255.255.255".into(),
                    grouping: "@FirewallAPI.dll,-28752".into(),
                },
                RuleInfo {
                    name: "Remote Desktop - User Mode (UDP-In)".into(),
                    enabled: true,
                    protocol: "UDP".into(),
                    local_ports: "3389".into(),
                    remote_addresses: "84.229.10.4/255.255.255.255,10.0.0.5/255.255.255.255,127.0.0.1/255.255.255.255".into(),
                    grouping: "@FirewallAPI.dll,-28752".into(),
                },
            ],
            rdp_enabled: Some(true),
            nla_required: Some(true),
            port_listening: true,
            error: None,
        }),
        Request::Sessions => Response::Sessions(vec![
            SessionInfo { id: 1, win_station: "Console".into(), user: "OMER".into(), domain: "PC".into(), state: "Active".into(), ..Default::default() },
            SessionInfo {
                id: 3,
                win_station: "RDP-Tcp#4".into(),
                user: "admin".into(),
                domain: "PC".into(),
                client_name: "LAPTOP".into(),
                client_address: "84.229.10.4".into(),
                state: "Active".into(),
            },
            SessionInfo { id: 65536, win_station: "RDP-Tcp".into(), state: "Listen".into(), ..Default::default() },
        ]),
        Request::Kick { .. } => Response::Ok,
        Request::History => {
            let row = |user: &str, address: &str, ago: i64, len: Option<i64>, signed_out: bool| {
                let start = Utc::now() - chrono::Duration::minutes(ago);
                Connection {
                    user: format!("PC\\{user}"),
                    address: address.into(),
                    start,
                    end: len.map(|m| start + chrono::Duration::minutes(m)),
                    signed_out,
                    active: len.is_none() && ago < 60,
                }
            };
            let mut list = vec![row("admin", "84.229.10.4", 42, None, false), row("support", "203.0.113.7", 300, Some(95), true)];
            list.extend((1..20).map(|d| row("backup-admin", "2001:db8:1:2::15", d * 1440, (d != 3).then_some(d * 7 - 7), d % 2 == 0)));
            Response::History(list)
        }
        Request::Bans => Response::Bans(f.bans.clone()),
        Request::Ban { ip } => {
            f.bans.push(Ban { ip, reason: "manual".into(), banned_at: Utc::now(), until: None, failures: 0 });
            Response::Ok
        }
        Request::Unban { ip } => {
            f.bans.retain(|b| b.ip != ip);
            Response::Ok
        }
        Request::RdpConfig => Response::RdpConfig(RdpConfigView {
            config: f.rdp_config,
            policy: vec![],
            pending_until: f.rdp_pending,
        }),
        Request::SetRdpConfig(c) => {
            if c.nla && c.security == SecurityLayer::Rdp {
                return Err("NLA needs the Negotiate or TLS security layer.".into());
            }
            if c != f.rdp_config {
                f.rdp_config = c;
                f.rdp_pending = Some(Utc::now() + Duration::seconds(rdpguard_core::rdpconfig::CONFIRM_SECS));
            }
            Response::RdpConfig(RdpConfigView { config: f.rdp_config, policy: vec![], pending_until: f.rdp_pending })
        }
        Request::ConfirmRdpConfig => {
            f.rdp_pending = None;
            Response::Ok
        }
        Request::RdpExtras => Response::RdpExtras(RdpExtrasView { extras: f.extras.clone(), policy: vec![], is_server: true }),
        Request::SetRdpExtras(e) => {
            f.extras = e;
            Response::RdpExtras(RdpExtrasView { extras: f.extras.clone(), policy: vec![], is_server: true })
        }
        Request::Lockout => Response::Lockout(f.lockout),
        Request::SetLockout(p) => {
            if p.threshold > 0 && p.duration_min != 0 && p.duration_min < p.window_min {
                return Err("The lockout duration must be at least the counter reset time.".into());
            }
            f.lockout = p;
            Response::Lockout(p)
        }
        Request::RdpUsers => Response::RdpUsers(f.rdp_users.clone()),
        Request::AddRdpUser { name } => {
            f.rdp_users.push(format!("PC\\{}", name.trim()));
            Response::RdpUsers(f.rdp_users.clone())
        }
        Request::RemoveRdpUser { name } => {
            f.rdp_users.retain(|u| *u != name);
            Response::RdpUsers(f.rdp_users.clone())
        }
        Request::RemoteAccess => Response::RemoteAccess(f.remote_access.clone()),
        Request::SetRemoteAccess(on) => {
            f.remote_access.enabled = on;
            f.remote_access.running = on;
            Response::RemoteAccess(f.remote_access.clone())
        }
        Request::SendMessage { .. } | Request::RestartRdp => Response::Ok,
        Request::Licensing => Response::Licensing(Licensing {
            is_server: true,
            session_host: Some(false),
            licensing_type: Some(5),
            grace_days: None,
            note: None,
        }),
        Request::Logs { .. } => Response::Logs(vec![
            "2026-12-17 14:02:11.120 [INFO] Service starting (v1.0.0)".into(),
            "2026-12-17 14:02:11.480 [INFO] Restored persisted RDP scope".into(),
            "2026-12-17 14:20:03.002 [INFO] RDP scope applied: WhiteList".into(),
            "2026-12-17 14:31:44.913 [WARN] Banned 45.143.200.17 (7 failed logons in 10 min)".into(),
            "2026-12-17 14:40:00.000 [ERROR] example error line".into(),
        ]),
    })
}
