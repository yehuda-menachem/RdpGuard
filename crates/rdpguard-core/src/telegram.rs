//! Telegram bot: full remote control + alerts, via Bot API long polling.
//! OWNER: telegram agent. Contract below must keep its signatures.
//!
//! Layout: the network loop (`run`, `Api`) is thin; command parsing (`parse_command`), execution
//! (`execute`, through a `Dispatch`-like closure) and reply formatting (`format_*`) are pure so the
//! tests exercise them without a network or a service.
//!
//! Security notes:
//! - The bot token is part of every request URL. It is never logged: network errors are reduced to
//!   a generic description (`describe_err`) and only Telegram's own `description` field is logged.
//! - Commands queued while the service was down are never executed: the first poll after start (or
//!   after a token change) drops the backlog, and any message older than `MAX_MESSAGE_AGE_SECS` is
//!   ignored (covers long network outages too).
//! - Dangerous commands (`/open all`, `/lockdown`) need an explicit `confirm` argument.

use crate::ipc::{Request, Response};
use crate::model::{ApplyDefaultOutcome, Ban, Client, RdpState, RdpTask, Scope, SessionInfo, Status};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The same handler the pipe server uses: every bot command becomes a `Request`.
pub type Dispatch = Arc<dyn Fn(Request) -> Response + Send + Sync>;

const API_BASE: &str = "https://api.telegram.org/bot";
const POLL_TIMEOUT_SECS: u64 = 25;
const HTTP_TIMEOUT_SECS: u64 = 35;
const DISABLED_SLEEP: Duration = Duration::from_secs(10);
const ERROR_BACKOFF: Duration = Duration::from_secs(15);
const AUTH_ERROR_BACKOFF: Duration = Duration::from_secs(60);
/// Telegram allows 4096 UTF-16 units per message; stay safely under it.
const MAX_REPLY_CHARS: usize = 4000;
/// Messages older than this are dropped instead of executed.
const MAX_MESSAGE_AGE_SECS: i64 = 300;
/// Minimum interval between "not authorized" replies to the same chat.
const UNAUTHORIZED_REPLY_INTERVAL: Duration = Duration::from_secs(600);
const MAX_OPEN_MINUTES: u32 = 7 * 24 * 60;
const DEFAULT_LOG_LINES: usize = 20;
const MAX_LOG_LINES: usize = 50;

/// Start the bot loop on a background thread. Re-reads settings every cycle, so enabling it or
/// changing the token in Settings takes effect without a restart.
pub fn spawn(dispatch: Dispatch) {
    let spawned = std::thread::Builder::new()
        .name("telegram-bot".into())
        .spawn(move || run(dispatch));
    if let Err(e) = spawned {
        crate::error!("Telegram: failed to start the bot thread: {e}");
    }
}

/// Fire-and-forget alert to every allowed chat (no-op when the bot is disabled).
pub fn alert(text: &str) {
    let tg = crate::store::settings().telegram;
    if !tg.enabled || !is_plausible_token(&tg.bot_token) || tg.allowed_chat_ids.is_empty() {
        return;
    }
    let text = truncate(text);
    let spawned = std::thread::Builder::new().name("telegram-alert".into()).spawn(move || {
        let api = Api::new(tg.bot_token);
        for chat in tg.allowed_chat_ids {
            if let Err(e) = api.send_message(chat, &text) {
                crate::warn!("Telegram: alert to chat {chat} failed: {e}");
            }
        }
    });
    if let Err(e) = spawned {
        crate::error!("Telegram: failed to start the alert thread: {e}");
    }
}

// ───────────────────────────── network loop ─────────────────────────────

fn run(dispatch: Dispatch) {
    // `None` = backlog not yet skipped for the current token.
    let mut offset: Option<i64> = None;
    let mut active_token = String::new();
    let mut warned_bad_token = false;
    let mut unauthorized_replies: HashMap<i64, Instant> = HashMap::new();
    let mut api: Option<Api> = None;

    loop {
        let settings = crate::store::settings();
        let tg = &settings.telegram;
        if !tg.enabled || tg.bot_token.trim().is_empty() {
            std::thread::sleep(DISABLED_SLEEP);
            continue;
        }
        let token = tg.bot_token.trim();
        if !is_plausible_token(token) {
            if !warned_bad_token {
                crate::warn!("Telegram: the configured bot token is malformed; bot is idle");
                warned_bad_token = true;
            }
            std::thread::sleep(DISABLED_SLEEP);
            continue;
        }
        warned_bad_token = false;
        if token != active_token {
            active_token = token.to_string();
            api = Some(Api::new(active_token.clone()));
            offset = None;
        }
        let Some(client) = api.as_ref() else {
            std::thread::sleep(DISABLED_SLEEP);
            continue;
        };

        // First successful contact: drop everything queued before now.
        let Some(next) = offset else {
            match client.get_updates(-1, 0) {
                Ok(updates) => {
                    let skip_to = updates.iter().map(|u| u.update_id + 1).max().unwrap_or(0);
                    offset = Some(skip_to);
                    crate::info!("Telegram: bot connected; skipped {} stale update(s)", updates.len());
                }
                Err(e) => backoff(&e),
            }
            continue;
        };

        let updates = match client.get_updates(next, POLL_TIMEOUT_SECS) {
            Ok(u) => u,
            Err(e) => {
                backoff(&e);
                continue;
            }
        };
        let he = settings.language == "he";
        let now = Utc::now().timestamp();
        for upd in updates {
            offset = Some(offset.unwrap_or(0).max(upd.update_id + 1));
            let Some(msg) = upd.message else { continue };
            let Some(text) = msg.text.as_deref() else { continue };
            if now - msg.date > MAX_MESSAGE_AGE_SECS {
                crate::warn!("Telegram: ignored a stale message from chat {}", msg.chat.id);
                continue;
            }
            let chat = msg.chat.id;
            let user = msg.from.as_ref().map(User::display).unwrap_or_default();
            let sender = msg.from.as_ref().map(|u| u.id);
            if !is_authorized(chat, sender, &tg.allowed_chat_ids) {
                crate::warn!("Telegram: unauthorized message from chat {chat} (user '{user}')");
                let due = unauthorized_replies
                    .get(&chat)
                    .is_none_or(|t| t.elapsed() >= UNAUTHORIZED_REPLY_INTERVAL);
                if due {
                    unauthorized_replies.insert(chat, Instant::now());
                    reply(client, chat, &unauthorized_text(he, chat, sender));
                }
                continue;
            }
            let first_word = text.split_whitespace().next().unwrap_or("");
            crate::info!("Telegram: chat {chat} (user '{user}') sent {}", sanitize_for_log(first_word));
            let answer = handle_text(text, he, Local::now(), &*dispatch);
            reply(client, chat, &answer);
        }
    }
}

fn reply(api: &Api, chat: i64, text: &str) {
    if let Err(e) = api.send_message(chat, text) {
        crate::warn!("Telegram: reply to chat {chat} failed: {e}");
    }
}

fn backoff(e: &ApiError) {
    crate::warn!("Telegram: getUpdates failed: {e}");
    std::thread::sleep(if e.is_auth() { AUTH_ERROR_BACKOFF } else { ERROR_BACKOFF });
}

/// A Bot API token looks like `123456:ABC-def_xyz`. Rejecting anything else keeps odd characters
/// out of the request URL.
fn is_plausible_token(token: &str) -> bool {
    let token = token.trim();
    match token.split_once(':') {
        Some((id, secret)) => {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && !secret.is_empty()
                && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        }
        None => false,
    }
}

fn sanitize_for_log(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(40).collect()
}

#[derive(Debug)]
enum ApiError {
    /// Transport failure; the text never contains the URL.
    Network(String),
    /// Telegram answered with an error (status code + its own description).
    Api { status: u16, description: String },
}

impl ApiError {
    fn is_auth(&self) -> bool {
        matches!(self, ApiError::Api { status: 401 | 403 | 404, .. })
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(s) => write!(f, "network error: {s}"),
            ApiError::Api { status, description } => write!(f, "HTTP {status}: {description}"),
        }
    }
}

/// Describe a ureq error without ever including the request URL (which carries the token).
fn describe_err(e: &ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(c) => format!("HTTP status {c}"),
        ureq::Error::Timeout(_) => "timeout".into(),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::ConnectionFailed => "connection failed".into(),
        ureq::Error::Io(io) => format!("I/O error ({:?})", io.kind()),
        ureq::Error::Json(_) => "invalid JSON in response".into(),
        _ => "request failed".into(),
    }
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    chat: Chat,
    from: Option<User>,
    text: Option<String>,
    #[serde(default)]
    date: i64,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
}

#[derive(Deserialize)]
struct User {
    #[serde(default)]
    id: i64,
    username: Option<String>,
    first_name: Option<String>,
}

impl User {
    fn display(&self) -> String {
        let raw = match (&self.username, &self.first_name) {
            (Some(u), _) => format!("@{u}"),
            (None, Some(n)) => n.clone(),
            (None, None) => String::new(),
        };
        sanitize_for_log(&raw)
    }
}

struct Api {
    agent: ureq::Agent,
    token: String,
}

impl Api {
    fn new(token: String) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(HTTP_TIMEOUT_SECS)))
            .http_status_as_error(false)
            .build()
            .into();
        Api { agent, token: token.trim().to_string() }
    }

    fn url(&self, method: &str) -> String {
        format!("{API_BASE}{}/{method}", self.token)
    }

    fn get_updates(&self, offset: i64, timeout: u64) -> Result<Vec<Update>, ApiError> {
        let url = format!(
            "{}?timeout={timeout}&offset={offset}&allowed_updates=%5B%22message%22%5D",
            self.url("getUpdates")
        );
        let resp = self.agent.get(&url).call().map_err(|e| ApiError::Network(describe_err(&e)))?;
        Self::parse(resp).map(Option::unwrap_or_default)
    }

    fn send_message(&self, chat_id: i64, text: &str) -> Result<(), ApiError> {
        let body = serde_json::json!({ "chat_id": chat_id, "text": truncate(text) });
        let resp = self
            .agent
            .post(&self.url("sendMessage"))
            .send_json(&body)
            .map_err(|e| ApiError::Network(describe_err(&e)))?;
        Self::parse::<serde_json::Value>(resp).map(|_| ())
    }

    fn parse<T: serde::de::DeserializeOwned>(
        mut resp: ureq::http::Response<ureq::Body>,
    ) -> Result<Option<T>, ApiError> {
        let status = resp.status().as_u16();
        let parsed: Result<ApiResponse<T>, _> = resp.body_mut().read_json();
        match parsed {
            Ok(r) if r.ok && (200..300).contains(&status) => Ok(r.result),
            Ok(r) => Err(ApiError::Api {
                status,
                description: sanitize_for_log(&r.description.unwrap_or_else(|| "unknown error".into())),
            }),
            Err(e) => Err(ApiError::Api { status, description: describe_err(&e) }),
        }
    }
}

// ───────────────────────────── pure logic ─────────────────────────────

fn t(he: bool, he_text: &str, en_text: &str) -> String {
    if he { he_text } else { en_text }.to_string()
}

fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_REPLY_CHARS {
        return text.to_string();
    }
    let mut s: String = text.chars().take(MAX_REPLY_CHARS - 2).collect();
    s.push_str("\n…");
    s
}

/// A private chat (positive id) is the user. A group (negative id) must be allowed AND the sender's
/// own user id must be allowed too, so not every member of an allowed group can drive the server.
fn is_authorized(chat_id: i64, sender: Option<i64>, allowed: &[i64]) -> bool {
    allowed.contains(&chat_id) && (chat_id > 0 || sender.is_some_and(|s| allowed.contains(&s)))
}

fn unauthorized_text(he: bool, chat_id: i64, sender: Option<i64>) -> String {
    if let (true, Some(user)) = (chat_id < 0, sender) {
        return if he {
            format!("אין הרשאה. בקבוצה צריך להוסיף ב-RdpGuard, במסך ניהול מרחוק, גם את מזהה הקבוצה ({chat_id}) וגם את מזהה המשתמש שלך ({user}).")
        } else {
            format!("Not authorized. In a group, add both the group id ({chat_id}) and your user id ({user}) in RdpGuard, on the Remote management page.")
        };
    }
    if he {
        format!("אין הרשאה. מזהה הצ'אט שלך הוא {chat_id} — הוסף אותו ב-RdpGuard, במסך ניהול מרחוק.")
    } else {
        format!("Not authorized. Your chat id is {chat_id} — add it in RdpGuard, on the Remote management page.")
    }
}

/// The full decision for one incoming message: unauthorized chats get the refusal text and nothing
/// is dispatched; authorized chats get their command executed.
#[cfg_attr(not(test), allow(dead_code))]
fn process_message(
    chat_id: i64,
    sender: Option<i64>,
    text: &str,
    allowed: &[i64],
    he: bool,
    now: DateTime<Local>,
    dispatch: &dyn Fn(Request) -> Response,
) -> String {
    if !is_authorized(chat_id, sender, allowed) {
        return unauthorized_text(he, chat_id, sender);
    }
    handle_text(text, he, now, dispatch)
}

#[derive(Debug, Clone, PartialEq)]
enum Command {
    Help,
    Status,
    Open { scope: Scope, minutes: u32, confirmed: bool },
    Close,
    Lockdown { confirmed: bool },
    Default,
    Sessions,
    Kick { id: u32, logoff: bool },
    Bans,
    Ban { ip: String },
    Unban { ip: String },
    Whitelist,
    Logs { lines: usize },
}

#[derive(Debug, Clone, PartialEq)]
enum ParseError {
    /// Plain text, not a `/command`.
    NotCommand,
    Unknown(String),
    /// Known command, bad arguments; holds the usage line.
    Usage(&'static str),
    BadScope(String),
    BadMinutes(String),
}

fn parse_command(text: &str) -> Result<Command, ParseError> {
    let mut words = text.split_whitespace();
    let first = words.next().ok_or(ParseError::NotCommand)?;
    let name = first.strip_prefix('/').ok_or(ParseError::NotCommand)?;
    // `/cmd@BotName` → `cmd`
    let name = name.split('@').next().unwrap_or("").to_ascii_lowercase();
    let args: Vec<&str> = words.collect();
    let is_confirm = |s: &&str| s.eq_ignore_ascii_case("confirm");

    let cmd = match name.as_str() {
        "start" | "help" => Command::Help,
        "status" => Command::Status,
        "open" => {
            const USAGE: &str = "/open <scope> <minutes>";
            let (scope_arg, min_arg) = match args.as_slice() {
                [s, m] => (*s, *m),
                [s, m, c] if is_confirm(c) => (*s, *m),
                _ => return Err(ParseError::Usage(USAGE)),
            };
            let scope = Scope::parse(scope_arg).ok_or_else(|| ParseError::BadScope(scope_arg.into()))?;
            let minutes = min_arg
                .parse::<u32>()
                .ok()
                .filter(|m| (1..=MAX_OPEN_MINUTES).contains(m))
                .ok_or_else(|| ParseError::BadMinutes(min_arg.into()))?;
            Command::Open { scope, minutes, confirmed: args.len() == 3 }
        }
        "close" => Command::Close,
        "lockdown" => match args.as_slice() {
            [] => Command::Lockdown { confirmed: false },
            [c] if is_confirm(c) => Command::Lockdown { confirmed: true },
            _ => return Err(ParseError::Usage("/lockdown confirm")),
        },
        "default" => Command::Default,
        "sessions" => Command::Sessions,
        "kick" | "logoff" => {
            let logoff = name == "logoff";
            let usage = if logoff { "/logoff <id>" } else { "/kick <id>" };
            match args.as_slice() {
                [id] => Command::Kick { id: id.parse().map_err(|_| ParseError::Usage(usage))?, logoff },
                _ => return Err(ParseError::Usage(usage)),
            }
        }
        "bans" => Command::Bans,
        "ban" => match args.as_slice() {
            [ip] => Command::Ban { ip: (*ip).to_string() },
            _ => return Err(ParseError::Usage("/ban <ip>")),
        },
        "unban" => match args.as_slice() {
            [ip] => Command::Unban { ip: (*ip).to_string() },
            _ => return Err(ParseError::Usage("/unban <ip>")),
        },
        "whitelist" => Command::Whitelist,
        "logs" => match args.as_slice() {
            [] => Command::Logs { lines: DEFAULT_LOG_LINES },
            [n] => {
                let n: usize = n.parse().map_err(|_| ParseError::Usage("/logs [n]"))?;
                Command::Logs { lines: n.clamp(1, MAX_LOG_LINES) }
            }
            _ => return Err(ParseError::Usage("/logs [n]")),
        },
        _ => return Err(ParseError::Unknown(first.to_string())),
    };
    Ok(cmd)
}

fn handle_text(text: &str, he: bool, now: DateTime<Local>, dispatch: &dyn Fn(Request) -> Response) -> String {
    let out = match parse_command(text) {
        Ok(cmd) => execute(cmd, he, now, dispatch),
        Err(e) => format_parse_error(&e, he),
    };
    truncate(&out)
}

fn format_parse_error(e: &ParseError, he: bool) -> String {
    match e {
        ParseError::NotCommand => t(he, "שלח /help לרשימת הפקודות.", "Send /help for the list of commands."),
        ParseError::Unknown(c) => {
            let c = sanitize_for_log(c);
            if he {
                format!("פקודה לא מוכרת: {c}\nשלח /help לרשימת הפקודות.")
            } else {
                format!("Unknown command: {c}\nSend /help for the list of commands.")
            }
        }
        ParseError::Usage(u) => format!("{}: {u}", t(he, "שימוש", "Usage")),
        ParseError::BadScope(s) => {
            let s = sanitize_for_log(s);
            let names: Vec<&str> = Scope::ALL.iter().map(|s| s.short_name()).collect();
            if he {
                format!("טווח לא מוכר: {s}\nאפשרויות: {}", names.join(", "))
            } else {
                format!("Unknown scope: {s}\nOptions: {}", names.join(", "))
            }
        }
        ParseError::BadMinutes(m) => {
            let m = sanitize_for_log(m);
            if he {
                format!("מספר דקות לא תקין: {m} (1-{MAX_OPEN_MINUTES})")
            } else {
                format!("Invalid minutes: {m} (1-{MAX_OPEN_MINUTES})")
            }
        }
    }
}

fn execute(cmd: Command, he: bool, now: DateTime<Local>, dispatch: &dyn Fn(Request) -> Response) -> String {
    match cmd {
        Command::Help => help_text(he),
        Command::Status => match dispatch(Request::Status) {
            Response::Status(s) => format_status(&s, he, now.with_timezone(&Utc)),
            other => unexpected(other, he),
        },
        Command::Open { scope: Scope::RemoteSystems, minutes, confirmed: false } => {
            if he {
                format!(
                    "⚠️ פתיחה ל-all חושפת את RDP לכל האינטרנט.\nלאישור שלח: /open all {minutes} confirm"
                )
            } else {
                format!(
                    "⚠️ Opening to 'all' exposes RDP to the whole internet.\nTo confirm send: /open all {minutes} confirm"
                )
            }
        }
        Command::Open { scope, minutes, .. } => match dispatch(Request::Open { scope, minutes, start: None }) {
            Response::Ok => {
                let until = (now + chrono::Duration::minutes(i64::from(minutes))).format("%H:%M");
                if he {
                    format!("✅ נפתח ({}) ל-{minutes} דקות, עד {until}. לאחר מכן חזרה לברירת המחדל.", scope.short_name())
                } else {
                    format!("✅ Opened ({}) for {minutes} min, until {until}. Then back to the default.", scope.short_name())
                }
            }
            other => unexpected(other, he),
        },
        Command::Close => match dispatch(Request::SkipCountdown) {
            Response::Ok => t(he, "✅ החלון נסגר, ברירת המחדל הוחלה.", "✅ Window closed, default applied."),
            Response::Error(_) => match dispatch(Request::ApplyDefaultNow) {
                Response::ApplyDefault(o) => format_outcome(o, he),
                Response::Ok => format_outcome(ApplyDefaultOutcome::Applied, he),
                other => unexpected(other, he),
            },
            other => unexpected(other, he),
        },
        Command::Lockdown { confirmed: false } => t(
            he,
            "⚠️ נעילה תסגור את RDP לכולם ותבטל משימות מתוזמנות.\nלאישור שלח: /lockdown confirm",
            "⚠️ Lockdown closes RDP for everyone and cancels scheduled tasks.\nTo confirm send: /lockdown confirm",
        ),
        Command::Lockdown { confirmed: true } => match dispatch(Request::Lockdown) {
            Response::Ok => t(he, "🔒 מצב נעילה הופעל.", "🔒 Lockdown activated."),
            other => unexpected(other, he),
        },
        Command::Default => match dispatch(Request::ApplyDefaultNow) {
            Response::ApplyDefault(o) => format_outcome(o, he),
            Response::Ok => format_outcome(ApplyDefaultOutcome::Applied, he),
            other => unexpected(other, he),
        },
        Command::Sessions => match dispatch(Request::Sessions) {
            Response::Sessions(list) => format_sessions(&list, he),
            other => unexpected(other, he),
        },
        Command::Kick { id, logoff } => match dispatch(Request::Kick { id, logoff }) {
            Response::Ok => match (logoff, he) {
                (true, true) => format!("✅ סשן {id} נותק והמשתמש הוצא (logoff)."),
                (true, false) => format!("✅ Session {id} logged off."),
                (false, true) => format!("✅ סשן {id} נותק."),
                (false, false) => format!("✅ Session {id} disconnected."),
            },
            other => unexpected(other, he),
        },
        Command::Bans => match dispatch(Request::Bans) {
            Response::Bans(list) => format_bans(&list, he),
            other => unexpected(other, he),
        },
        Command::Ban { ip } => match dispatch(Request::Ban { ip: ip.clone() }) {
            Response::Ok => format!("⛔ {} {ip}", t(he, "נחסם:", "Banned:")),
            other => unexpected(other, he),
        },
        Command::Unban { ip } => match dispatch(Request::Unban { ip: ip.clone() }) {
            Response::Ok => format!("✅ {} {ip}", t(he, "שוחרר:", "Unbanned:")),
            other => unexpected(other, he),
        },
        Command::Whitelist => match dispatch(Request::GetLists) {
            Response::Lists { white_list, always_on } => format_lists(&white_list, &always_on, he),
            other => unexpected(other, he),
        },
        Command::Logs { lines } => match dispatch(Request::Logs { lines }) {
            Response::Logs(l) if l.is_empty() => t(he, "אין רשומות יומן.", "No log entries."),
            Response::Logs(l) => tail_to_fit(&l),
            other => unexpected(other, he),
        },
    }
}

/// Keep the newest log lines that fit in one message.
fn tail_to_fit(lines: &[String]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut total = 0;
    for line in lines.iter().rev() {
        let len = line.chars().count() + 1;
        if total + len > MAX_REPLY_CHARS && !kept.is_empty() {
            break;
        }
        total += len;
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

fn unexpected(r: Response, he: bool) -> String {
    match r {
        Response::Error(e) => format!("❌ {} {e}", t(he, "שגיאה:", "Error:")),
        _ => t(he, "❌ תשובה לא צפויה מהשירות.", "❌ Unexpected response from the service."),
    }
}

fn help_text(he: bool) -> String {
    let scopes: Vec<&str> = Scope::ALL.iter().map(|s| s.short_name()).collect();
    let scopes = scopes.join(", ");
    if he {
        format!(
            "RdpGuard — פקודות:\n\
             /status — מצב נוכחי\n\
             /open <טווח> <דקות> — פתיחה לזמן מוגבל ({scopes})\n\
             /open all <דקות> confirm — פתיחה לכל האינטרנט\n\
             /close — סגירת החלון הנוכחי\n\
             /default — החלת ברירת המחדל\n\
             /lockdown confirm — נעילה מלאה\n\
             /sessions — סשנים פעילים\n\
             /kick <id> — ניתוק סשן\n\
             /logoff <id> — הוצאת משתמש\n\
             /bans — כתובות חסומות\n\
             /ban <ip> — חסימת כתובת\n\
             /unban <ip> — שחרור כתובת\n\
             /whitelist — רשימות הגישה\n\
             /logs [n] — שורות אחרונות מהיומן"
        )
    } else {
        format!(
            "RdpGuard — commands:\n\
             /status — current state\n\
             /open <scope> <minutes> — open for a limited time ({scopes})\n\
             /open all <minutes> confirm — open to the whole internet\n\
             /close — end the current window\n\
             /default — apply the default scope\n\
             /lockdown confirm — full lockdown\n\
             /sessions — RDP sessions\n\
             /kick <id> — disconnect a session\n\
             /logoff <id> — log a session off\n\
             /bans — banned addresses\n\
             /ban <ip> — ban an address\n\
             /unban <ip> — unban an address\n\
             /whitelist — access lists\n\
             /logs [n] — latest log lines"
        )
    }
}

fn scope_label(scope: Scope, he: bool) -> String {
    let (h, e) = match scope {
        Scope::CloseRdp => ("סגור", "closed"),
        Scope::RemoteSystems => ("פתוח לכל האינטרנט", "open to ALL (internet)"),
        Scope::WhiteList => ("פתוח לרשימה הלבנה", "open to whitelist"),
        Scope::LocalComputersAndWhiteList => ("פתוח לרשת המקומית + רשימה לבנה", "open to local network + whitelist"),
        Scope::LocalComputers => ("פתוח לרשת המקומית", "open to local network"),
    };
    format!("{} ({})", t(he, h, e), scope.short_name())
}

/// Summarize the live firewall state. `None` when the rules disagree.
fn current_scope(r: &RdpState) -> Option<Scope> {
    let checks = [
        (r.open_for_all, Scope::RemoteSystems),
        (r.open_for_local_and_whitelist, Scope::LocalComputersAndWhiteList),
        (r.open_for_whitelist, Scope::WhiteList),
        (r.open_for_local, Scope::LocalComputers),
    ];
    if let Some((_, s)) = checks.iter().find(|(v, _)| *v == Some(true)) {
        return Some(*s);
    }
    // List-based flags are None when their list is empty; only the address-free ones count as mixed.
    if r.open_for_all.is_none() || r.open_for_local.is_none() {
        return None;
    }
    Some(Scope::CloseRdp)
}

fn fmt_remaining(secs: i64, he: bool) -> String {
    if secs < 60 {
        return t(he, "פחות מדקה", "<1m");
    }
    let mins = secs / 60;
    let (h, m) = (mins / 60, mins % 60);
    match (h, he) {
        (0, true) => format!("{m} ד'"),
        (0, false) => format!("{m}m"),
        (_, true) => format!("{h} ש' {m:02} ד'"),
        (_, false) => format!("{h}h {m:02}m"),
    }
}

fn leg_target(leg: &RdpTask, default_scope: Scope, he: bool) -> String {
    if leg.is_revert_to_default {
        format!("{} → {}", t(he, "ברירת מחדל", "default"), scope_label(default_scope, he))
    } else {
        scope_label(leg.action, he)
    }
}

fn format_status(s: &Status, he: bool, now: DateTime<Utc>) -> String {
    let mut out = Vec::new();
    out.push(format!("RdpGuard {}", s.version));
    let state = match current_scope(&s.rdp) {
        Some(sc) => scope_label(sc, he),
        None => t(he, "מעורב (חוקים לא עקביים)", "mixed (rules disagree)"),
    };
    out.push(format!("RDP: {state}"));
    if s.rdp.open_for_always_on == Some(true) {
        out.push(t(he, "רשימת Always-On: פתוחה", "Always-on list: open"));
    }
    let port_note = if s.rdp.port_fallback { t(he, " (ברירת מחדל)", " (fallback)") } else { String::new() };
    out.push(format!("{} {}{port_note}", t(he, "פורט:", "Port:"), s.rdp.port));
    if s.lockdown {
        out.push(t(he, "🔒 מצב נעילה פעיל", "🔒 Lockdown is ACTIVE"));
    }
    match &s.task {
        Some(task) if task.is_window_open(now) => {
            if let Some(next) = task.next_task.as_deref() {
                let left = fmt_remaining((next.date - now).num_seconds(), he);
                let at = next.date.with_timezone(&Local).format("%H:%M");
                out.push(format!(
                    "{} {} ({left}, {at}) → {}",
                    t(he, "⏳ חלון פתוח:", "⏳ Window open:"),
                    scope_label(task.action, he),
                    leg_target(next, s.default_scope, he)
                ));
            }
        }
        Some(task) => {
            if let Some(leg) = task.pending_leg() {
                let left = fmt_remaining((leg.date - now).num_seconds(), he);
                let at = leg.date.with_timezone(&Local).format("%d/%m %H:%M");
                out.push(format!(
                    "{} {} ({} {left}, {at})",
                    t(he, "📅 משימה הבאה:", "📅 Next task:"),
                    leg_target(leg, s.default_scope, he),
                    t(he, "בעוד", "in")
                ));
            }
        }
        None => out.push(t(he, "אין משימות מתוזמנות", "No scheduled tasks")),
    }
    out.push(format!("{} {}", t(he, "ברירת מחדל:", "Default:"), scope_label(s.default_scope, he)));
    out.push(format!("{} {}", t(he, "חסימות פעילות:", "Active bans:"), s.active_bans));
    if let Some(e) = &s.error {
        out.push(format!("⚠️ {e}"));
    }
    out.join("\n")
}

fn format_outcome(o: ApplyDefaultOutcome, he: bool) -> String {
    match o {
        ApplyDefaultOutcome::Applied => t(he, "✅ ברירת המחדל הוחלה.", "✅ Default scope applied."),
        ApplyDefaultOutcome::DeferredActiveWindow => t(
            he,
            "⏳ יש חלון פתוח — ברירת המחדל תוחל בסיומו. לסגירה מיידית: /close",
            "⏳ A window is open — the default applies when it ends. To end it now: /close",
        ),
        ApplyDefaultOutcome::DeferredLockdown => {
            t(he, "🔒 מצב נעילה פעיל — ברירת המחדל לא הוחלה.", "🔒 Lockdown is active — default not applied.")
        }
    }
}

fn format_sessions(list: &[SessionInfo], he: bool) -> String {
    let rows: Vec<String> = list
        .iter()
        .filter(|s| !s.state.eq_ignore_ascii_case("listen"))
        .filter(|s| !(s.id == 0 && s.user.is_empty()))
        .map(|s| {
            let user = match (s.domain.is_empty(), s.user.is_empty()) {
                (_, true) => "-".to_string(),
                (true, false) => s.user.clone(),
                (false, false) => format!("{}\\{}", s.domain, s.user),
            };
            let addr = if s.client_address.is_empty() { "-" } else { &s.client_address };
            format!("#{} {user} {addr} [{}]", s.id, s.state)
        })
        .collect();
    if rows.is_empty() {
        return t(he, "אין סשנים.", "No sessions.");
    }
    format!("{}\n{}", t(he, "סשנים:", "Sessions:"), rows.join("\n"))
}

fn format_bans(list: &[Ban], he: bool) -> String {
    if list.is_empty() {
        return t(he, "אין כתובות חסומות.", "No banned addresses.");
    }
    let rows: Vec<String> = list
        .iter()
        .map(|b| {
            let until = match b.until {
                Some(u) => u.with_timezone(&Local).format("%d/%m %H:%M").to_string(),
                None => t(he, "קבוע", "permanent"),
            };
            format!("{} — {} ({}: {until})", b.ip, b.reason, t(he, "עד", "until"))
        })
        .collect();
    format!("{} ({})\n{}", t(he, "חסומים", "Banned"), list.len(), rows.join("\n"))
}

fn format_lists(white: &[Client], always_on: &[Client], he: bool) -> String {
    let fmt = |list: &[Client], show_open: bool| -> String {
        if list.is_empty() {
            return format!("  {}", t(he, "(ריק)", "(empty)"));
        }
        list.iter()
            .map(|c| {
                let name = if c.name.is_empty() { String::new() } else { format!(" — {}", c.name) };
                let open = if show_open && c.is_open { t(he, " [פתוח]", " [open]") } else { String::new() };
                format!("  {}{name}{open}", c.address)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        "{}\n{}\n{}\n{}",
        t(he, "רשימה לבנה:", "Whitelist:"),
        fmt(white, false),
        t(he, "Always-On:", "Always-on:"),
        fmt(always_on, true)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TaskState;
    use std::cell::RefCell;

    fn now() -> DateTime<Local> {
        Local::now()
    }

    /// A dispatch that records requests and answers from a fixed function.
    struct Recorder {
        calls: RefCell<Vec<String>>,
    }

    impl Recorder {
        fn new() -> Self {
            Recorder { calls: RefCell::new(Vec::new()) }
        }
        fn run(&self, text: &str, answer: impl Fn(&Request) -> Response) -> String {
            handle_text(text, false, now(), &|r: Request| {
                self.calls.borrow_mut().push(format!("{r:?}"));
                answer(&r)
            })
        }
    }

    #[test]
    fn parses_basic_and_bot_suffixed_commands() {
        assert_eq!(parse_command("/status"), Ok(Command::Status));
        assert_eq!(parse_command("/status@RdpGuardBot"), Ok(Command::Status));
        assert_eq!(parse_command("/HELP"), Ok(Command::Help));
        assert_eq!(parse_command("/start"), Ok(Command::Help));
        assert_eq!(
            parse_command("/open@MyBot whitelist 30"),
            Ok(Command::Open { scope: Scope::WhiteList, minutes: 30, confirmed: false })
        );
        assert_eq!(parse_command("/kick 3"), Ok(Command::Kick { id: 3, logoff: false }));
        assert_eq!(parse_command("/logoff 3"), Ok(Command::Kick { id: 3, logoff: true }));
        assert_eq!(parse_command("/ban 1.2.3.4"), Ok(Command::Ban { ip: "1.2.3.4".into() }));
        assert_eq!(parse_command("/logs"), Ok(Command::Logs { lines: 20 }));
        assert_eq!(parse_command("/logs 500"), Ok(Command::Logs { lines: 50 }));
        assert_eq!(parse_command("/logs 0"), Ok(Command::Logs { lines: 1 }));
    }

    #[test]
    fn rejects_unknown_and_plain_text() {
        assert_eq!(parse_command("/reboot"), Err(ParseError::Unknown("/reboot".into())));
        assert_eq!(parse_command("hello"), Err(ParseError::NotCommand));
        assert_eq!(parse_command("   "), Err(ParseError::NotCommand));
        assert!(matches!(parse_command("/kick abc"), Err(ParseError::Usage(_))));
        assert!(matches!(parse_command("/ban"), Err(ParseError::Usage(_))));
        assert!(matches!(parse_command("/lockdown now"), Err(ParseError::Usage(_))));
        let reply = Recorder::new().run("/reboot", |_| Response::Ok);
        assert!(reply.starts_with("Unknown command: /reboot"));
    }

    #[test]
    fn bad_minutes_are_rejected() {
        for m in ["0", "-5", "abc", "99999999999", "20000"] {
            assert_eq!(
                parse_command(&format!("/open local {m}")),
                Err(ParseError::BadMinutes(m.into())),
                "minutes {m}"
            );
        }
        assert!(matches!(parse_command("/open local"), Err(ParseError::Usage(_))));
        assert!(matches!(parse_command("/open local 5 please"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn scope_names_parse() {
        let cases = [
            ("close", Scope::CloseRdp),
            ("all", Scope::RemoteSystems),
            ("whitelist", Scope::WhiteList),
            ("local+whitelist", Scope::LocalComputersAndWhiteList),
            ("LOCAL", Scope::LocalComputers),
        ];
        for (name, scope) in cases {
            assert_eq!(
                parse_command(&format!("/open {name} 10")),
                Ok(Command::Open { scope, minutes: 10, confirmed: false })
            );
        }
        assert_eq!(parse_command("/open everyone 10"), Err(ParseError::BadScope("everyone".into())));
    }

    #[test]
    fn open_all_requires_confirmation() {
        let rec = Recorder::new();
        let reply = rec.run("/open all 30", |_| Response::Ok);
        assert!(rec.calls.borrow().is_empty(), "must not dispatch without confirm");
        assert!(reply.contains("/open all 30 confirm"));

        let reply = rec.run("/open all 30 confirm", |_| Response::Ok);
        assert_eq!(rec.calls.borrow().len(), 1);
        assert!(rec.calls.borrow()[0].contains("RemoteSystems"));
        assert!(reply.starts_with("✅"));
    }

    #[test]
    fn other_scopes_open_without_confirmation() {
        let rec = Recorder::new();
        rec.run("/open local 15", |_| Response::Ok);
        let calls = rec.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("LocalComputers") && calls[0].contains("minutes: 15"));
    }

    #[test]
    fn lockdown_requires_confirmation() {
        let rec = Recorder::new();
        let reply = rec.run("/lockdown", |_| Response::Ok);
        assert!(rec.calls.borrow().is_empty());
        assert!(reply.contains("/lockdown confirm"));
        rec.run("/lockdown@Bot confirm", |_| Response::Ok);
        assert_eq!(rec.calls.borrow().as_slice(), ["Lockdown"]);
    }

    #[test]
    fn close_falls_back_to_apply_default() {
        let rec = Recorder::new();
        let reply = rec.run("/close", |r| match r {
            Request::SkipCountdown => Response::Error("no active window".into()),
            _ => Response::ApplyDefault(ApplyDefaultOutcome::Applied),
        });
        assert_eq!(rec.calls.borrow().as_slice(), ["SkipCountdown", "ApplyDefaultNow"]);
        assert!(reply.contains("Default scope applied"));
    }

    #[test]
    fn service_errors_are_reported() {
        let rec = Recorder::new();
        let reply = rec.run("/ban bogus", |_| Response::Error("invalid IP".into()));
        assert_eq!(reply, "❌ Error: invalid IP");
    }

    #[test]
    fn unauthorized_chat_never_dispatches() {
        let called = RefCell::new(false);
        let d = |_: Request| {
            *called.borrow_mut() = true;
            Response::Ok
        };
        let reply = process_message(42, Some(42), "/open all 30 confirm", &[1, 2], false, now(), &d);
        assert!(!*called.borrow());
        assert_eq!(reply, "Not authorized. Your chat id is 42 — add it in RdpGuard, on the Remote management page.");
        assert!(process_message(42, Some(42), "/status", &[], true, now(), &d).contains("42"));
        assert!(!*called.borrow());
        // An allowed group, but the sender is not allowed: refused, and told both ids.
        let reply = process_message(-100, Some(7), "/status", &[-100, 2], false, now(), &d);
        assert!(!*called.borrow());
        assert!(reply.contains("-100") && reply.contains('7'), "{reply}");
        assert!(!is_authorized(-100, None, &[-100]));
        assert!(is_authorized(-100, Some(2), &[-100, 2]));

        let reply = process_message(2, Some(2), "/lockdown confirm", &[1, 2], false, now(), &d);
        assert!(*called.borrow());
        assert!(reply.contains("Lockdown"));
    }

    #[test]
    fn status_formatting() {
        let base = Utc::now();
        let mut open_leg = RdpTask::new(base - chrono::Duration::minutes(5), Scope::WhiteList);
        open_leg.state = TaskState::Executed;
        let mut close_leg = RdpTask::new(base + chrono::Duration::minutes(90), Scope::CloseRdp);
        close_leg.is_revert_to_default = true;
        open_leg.next_task = Some(Box::new(close_leg));
        let status = Status {
            version: "1.2.3".into(),
            task: Some(open_leg),
            rdp: RdpState {
                open_for_all: Some(false),
                open_for_local: Some(false),
                open_for_whitelist: Some(true),
                port: 3389,
                ..Default::default()
            },
            lockdown: true,
            default_scope: Scope::CloseRdp,
            active_bans: 4,
            error: None,
            rdp_pending_until: None,
        };
        let en = format_status(&status, false, base);
        assert!(en.contains("RdpGuard 1.2.3"), "{en}");
        assert!(en.contains("RDP: open to whitelist (whitelist)"), "{en}");
        assert!(en.contains("Lockdown is ACTIVE"), "{en}");
        assert!(en.contains("Window open"), "{en}");
        assert!(en.contains("1h 30m"), "{en}");
        assert!(en.contains("default → closed (close)"), "{en}");
        assert!(en.contains("Active bans: 4"), "{en}");
        assert!(en.contains("Port: 3389"), "{en}");

        let he = format_status(&status, true, base);
        assert!(he.contains("חסימות פעילות: 4"), "{he}");
        assert!(he.contains("מצב נעילה"), "{he}");

        let closed = Status {
            rdp: RdpState { open_for_all: Some(false), open_for_local: Some(false), ..Default::default() },
            ..Default::default()
        };
        let txt = format_status(&closed, false, base);
        assert!(txt.contains("RDP: closed (close)") && txt.contains("No scheduled tasks"), "{txt}");
        assert!(format_status(&Status::default(), false, base).contains("mixed"));
    }

    #[test]
    fn sessions_skip_listener_and_services() {
        let list = vec![
            SessionInfo { id: 0, win_station: "Services".into(), state: "Disconnected".into(), ..Default::default() },
            SessionInfo { id: 65536, win_station: "RDP-Tcp".into(), state: "Listen".into(), ..Default::default() },
            SessionInfo {
                id: 2,
                user: "bob".into(),
                domain: "CORP".into(),
                client_address: "10.0.0.5".into(),
                state: "Active".into(),
                ..Default::default()
            },
        ];
        assert_eq!(format_sessions(&list, false), "Sessions:\n#2 CORP\\bob 10.0.0.5 [Active]");
        assert_eq!(format_sessions(&list[..2], false), "No sessions.");
    }

    #[test]
    fn replies_are_truncated() {
        let long = "x".repeat(10_000);
        assert!(truncate(&long).chars().count() <= MAX_REPLY_CHARS);
        let lines: Vec<String> = (0..200).map(|i| format!("{i:03} {}", "y".repeat(60))).collect();
        let txt = tail_to_fit(&lines);
        assert!(txt.chars().count() <= MAX_REPLY_CHARS);
        assert!(txt.ends_with(&lines[199]));
    }

    #[test]
    fn token_shape_check() {
        assert!(is_plausible_token("123456:ABC-def_789"));
        assert!(!is_plausible_token(""));
        assert!(!is_plausible_token("abc:def"));
        assert!(!is_plausible_token("123:abc/../x"));
        assert!(!is_plausible_token("123:abc?x=1"));
    }

    #[test]
    fn hebrew_messages() {
        assert!(help_text(true).contains("פקודות"));
        assert!(unauthorized_text(true, 7, Some(7)).contains("7"));
        assert_eq!(format_parse_error(&ParseError::NotCommand, true), "שלח /help לרשימת הפקודות.");
    }
}
