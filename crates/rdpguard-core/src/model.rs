//! Data types shared by the service, the UI, the CLI and the Telegram bot.
//! Enums serialize by name, so reordering never changes the on-disk / wire meaning.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The RDP firewall scope. `CloseRdp` first: a missing value defaults to fully closed (fail-closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    CloseRdp,
    RemoteSystems,
    WhiteList,
    LocalComputersAndWhiteList,
    LocalComputers,
}

impl Scope {
    pub const ALL: [Scope; 5] = [
        Scope::CloseRdp,
        Scope::RemoteSystems,
        Scope::WhiteList,
        Scope::LocalComputersAndWhiteList,
        Scope::LocalComputers,
    ];

    /// Short CLI / Telegram names: close, all, whitelist, local+whitelist, local.
    pub fn short_name(self) -> &'static str {
        match self {
            Scope::CloseRdp => "close",
            Scope::RemoteSystems => "all",
            Scope::WhiteList => "whitelist",
            Scope::LocalComputersAndWhiteList => "local+whitelist",
            Scope::LocalComputers => "local",
        }
    }

    pub fn parse(s: &str) -> Option<Scope> {
        let s = s.trim().to_ascii_lowercase();
        Scope::ALL
            .into_iter()
            .find(|sc| sc.short_name() == s || format!("{sc:?}").eq_ignore_ascii_case(&s))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TaskState {
    #[default]
    InQueue,
    Executed,
    Canceled,
}

/// A whitelist / always-on entry. `is_open` only matters for the always-on list.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Client {
    pub address: String,
    pub name: String,
    pub is_open: bool,
}

/// A scheduled scope change, optionally chained to a follow-up (open now → revert later).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RdpTask {
    pub id: String,
    pub date: DateTime<Utc>,
    pub action: Scope,
    pub state: TaskState,
    pub next_task: Option<Box<RdpTask>>,
    /// Resolve the action from the CURRENT default at execution time; `action` is the fallback.
    pub is_revert_to_default: bool,
}

impl Default for RdpTask {
    fn default() -> Self {
        RdpTask::new(Utc::now(), Scope::CloseRdp)
    }
}

impl RdpTask {
    pub fn new(date: DateTime<Utc>, action: Scope) -> Self {
        RdpTask {
            id: uuid::Uuid::new_v4().simple().to_string(),
            date,
            action,
            state: TaskState::InQueue,
            next_task: None,
            is_revert_to_default: false,
        }
    }

    /// True when this chain still has a queued leg.
    pub fn has_pending(&self) -> bool {
        self.state == TaskState::InQueue
            || self.next_task.as_ref().is_some_and(|n| n.state == TaskState::InQueue)
    }

    /// The leg that should run next, if any.
    pub fn pending_leg(&self) -> Option<&RdpTask> {
        if self.state == TaskState::InQueue {
            Some(self)
        } else {
            self.next_task.as_deref().filter(|n| n.state == TaskState::InQueue)
        }
    }

    /// Open leg ran, close leg queued for the future: an access window is in progress.
    pub fn is_window_open(&self, now: DateTime<Utc>) -> bool {
        self.state == TaskState::Executed
            && self
                .next_task
                .as_ref()
                .is_some_and(|n| n.state == TaskState::InQueue && n.date > now)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BruteForceSettings {
    pub enabled: bool,
    /// Failed logons from one IP within `window_minutes` that trigger a ban.
    pub threshold: u32,
    pub window_minutes: u32,
    /// 0 = permanent until manually unbanned.
    pub ban_minutes: u32,
}

impl Default for BruteForceSettings {
    fn default() -> Self {
        BruteForceSettings { enabled: true, threshold: 5, window_minutes: 10, ban_minutes: 60 }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramSettings {
    pub enabled: bool,
    pub bot_token: String,
    /// Only these chat ids may command the bot or receive alerts.
    pub allowed_chat_ids: Vec<i64>,
    /// Push an alert when an RDP session connects.
    pub notify_sessions: bool,
    /// Push an alert when an IP is banned.
    pub notify_bans: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub language: String,
    pub default_state: Scope,
    pub suppress_internet_warning: bool,
    pub local_network_range: String,
    pub brute_force: BruteForceSettings,
    pub telegram: TelegramSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "he".into(),
            default_state: Scope::CloseRdp,
            suppress_internet_warning: false,
            local_network_range: crate::DEFAULT_LOCAL_RANGE.into(),
            brute_force: BruteForceSettings::default(),
            telegram: TelegramSettings::default(),
        }
    }
}

/// Live RDP firewall summary. `Option<bool>`: Some(true/false), or None when the matched rules disagree
/// (or, for list scopes, when the list is empty and there is nothing to compare).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RdpState {
    pub is_role_active: Option<bool>,
    pub open_for_all: Option<bool>,
    pub open_for_local: Option<bool>,
    pub open_for_whitelist: Option<bool>,
    pub open_for_local_and_whitelist: Option<bool>,
    pub open_for_always_on: Option<bool>,
    pub has_whitelist: bool,
    pub has_always_on: bool,
    pub port: u16,
    pub port_fallback: bool,
}

/// An IP blocked by brute-force protection (or manually).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ban {
    pub ip: String,
    pub reason: String,
    pub banned_at: DateTime<Utc>,
    /// None = permanent.
    pub until: Option<DateTime<Utc>>,
    pub failures: u32,
}

/// One Terminal Services session.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u32,
    pub win_station: String,
    pub user: String,
    pub domain: String,
    pub client_name: String,
    pub client_address: String,
    /// Active, Connected, Disconnected, Listen, ...
    pub state: String,
}

/// One past or current RDP connection. A reconnect to the same session is a connection of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    /// DOMAIN\name.
    pub user: String,
    pub address: String,
    pub start: DateTime<Utc>,
    /// None while connected, or when Windows never logged the end (power loss).
    pub end: Option<DateTime<Utc>>,
    /// Ended by signing out, not only by disconnecting.
    pub signed_out: bool,
    pub active: bool,
}

/// One matched inbound RDP firewall rule, for diagnostics.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RuleInfo {
    pub name: String,
    pub enabled: bool,
    pub protocol: String,
    pub local_ports: String,
    pub remote_addresses: String,
    pub grouping: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Diagnostics {
    pub state: RdpState,
    pub persisted_scope: Option<String>,
    pub local_range: String,
    pub rules: Vec<RuleInfo>,
    pub rdp_enabled: Option<bool>,
    pub nla_required: Option<bool>,
    pub port_listening: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApplyDefaultOutcome {
    Applied,
    DeferredActiveWindow,
    DeferredLockdown,
}

/// What the status poll returns: everything a front-end needs for its main screen.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub task: Option<RdpTask>,
    pub rdp: RdpState,
    pub lockdown: bool,
    pub default_scope: Scope,
    pub active_bans: usize,
    pub error: Option<String>,
    /// An RDP settings change reverts at this time unless confirmed.
    #[serde(default)]
    pub rdp_pending_until: Option<DateTime<Utc>>,
}
