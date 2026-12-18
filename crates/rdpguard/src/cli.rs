//! Command-line interface: `rdpguard <command>`. Talks to the service over the same pipe as the UI.

use anyhow::{bail, Context, Result};
use rdpguard_core::ipc::{call_ok, Request, Response};
use rdpguard_core::model::{Client, Scope};
use rdpguard_core::service;

const HELP: &str = "RdpGuard — time-windowed RDP access control

USAGE: rdpguard <command> [args]   (run from an elevated terminal)

  status                          current scope, window and bans
  open <scope> <minutes> [--at <local time YYYY-MM-DDTHH:MM>]
                                  open RDP, then revert to the default
                                  scopes: close | all | whitelist | local | local+whitelist
  close                           end the current window now (apply its end scope)
  cancel                          cancel a scheduled (not yet started) window
  lockdown                        EMERGENCY: disable every RDP rule, cancel all tasks
  default                         apply the configured default scope now
  whitelist|trusted list
  whitelist|trusted add <ip> [name]
  whitelist|trusted remove <ip>
  sessions                        list Terminal Services sessions
  kick <id> | logoff <id>         disconnect / log off a session
  bans | ban <ip> | unban <ip>
  logs [n]
  diag                            firewall diagnostics
  rdp                             RDP listener settings
  rdp on|off
  rdp port <n>                    restarts Remote Desktop Services (connections drop)
  rdp nla on|off
  rdp security rdp|negotiate|tls
  rdp encryption low|client|high|fips
  rdp confirm                     keep a change; unconfirmed changes revert after 3 minutes
  service install|uninstall|start|stop|status
  help";

pub fn run(args: &[String]) -> i32 {
    match exec(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

fn exec(args: &[String]) -> Result<()> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] | ["help" | "-h" | "--help"] => println!("{HELP}"),
        ["status"] => print_status()?,
        ["open", scope, minutes, rest @ ..] => {
            let scope = parse_scope(scope)?;
            let minutes: u32 = minutes.parse().context("minutes must be a whole number")?;
            let start = match rest {
                [] => None,
                ["--at", t] => Some(parse_local_time(t)?),
                _ => bail!("usage: open <scope> <minutes> [--at YYYY-MM-DDTHH:MM]"),
            };
            call_ok(&Request::Open { scope, minutes, start })?;
            println!("OK");
            print_status()?;
        }
        ["close"] => ok(Request::SkipCountdown)?,
        ["cancel"] => {
            let Response::Status(s) = call_ok(&Request::Status)? else { bail!("unexpected reply") };
            let task = s.task.filter(|t| t.has_pending()).context("nothing scheduled")?;
            ok(Request::CancelTask { id: task.id })?;
        }
        ["lockdown"] => ok(Request::Lockdown)?,
        ["default"] => {
            if let Response::ApplyDefault(o) = call_ok(&Request::ApplyDefaultNow)? {
                println!("{o:?}");
            }
        }
        [list @ ("whitelist" | "trusted"), rest @ ..] => edit_list(*list == "whitelist", rest)?,
        ["sessions"] => {
            if let Response::Sessions(list) = call_ok(&Request::Sessions)? {
                println!("{:<4} {:<14} {:<22} {:<18} STATE", "ID", "STATION", "USER", "CLIENT");
                for s in list {
                    let user = if s.domain.is_empty() { s.user } else { format!("{}\\{}", s.domain, s.user) };
                    println!("{:<4} {:<14} {:<22} {:<18} {}", s.id, s.win_station, user, s.client_address, s.state);
                }
            }
        }
        ["kick", id] => ok(Request::Kick { id: id.parse()?, logoff: false })?,
        ["logoff", id] => ok(Request::Kick { id: id.parse()?, logoff: true })?,
        ["bans"] => {
            if let Response::Bans(list) = call_ok(&Request::Bans)? {
                for b in list {
                    let until = b.until.map_or("permanent".to_string(), |u| u.with_timezone(&chrono::Local).format("%F %R").to_string());
                    println!("{:<16} until {:<17} {}", b.ip, until, b.reason);
                }
            }
        }
        ["ban", ip] => ok(Request::Ban { ip: ip.to_string() })?,
        ["unban", ip] => ok(Request::Unban { ip: ip.to_string() })?,
        ["logs", rest @ ..] => {
            let lines = rest.first().map_or(Ok(50), |n| n.parse()).context("n must be a number")?;
            if let Response::Logs(l) = call_ok(&Request::Logs { lines })? {
                l.iter().for_each(|x| println!("{x}"));
            }
        }
        ["diag"] => {
            if let Response::Diagnostics(d) = call_ok(&Request::Diagnostics)? {
                println!("{}", serde_json::to_string_pretty(&d)?);
            }
        }
        ["rdp", rest @ ..] => rdp(rest)?,
        ["service", cmd] => match *cmd {
            "install" => {
                service::install()?;
                println!("Service installed and running.");
            }
            "uninstall" => {
                service::uninstall()?;
                println!("Service removed (data kept in %ProgramData%\\RdpGuard).");
            }
            "start" => service::start()?,
            "stop" => service::stop()?,
            "status" => println!("{:?}", service::query()),
            _ => bail!("service install|uninstall|start|stop|status"),
        },
        _ => bail!("unknown command — run `rdpguard help`"),
    }
    Ok(())
}

fn ok(req: Request) -> Result<()> {
    call_ok(&req)?;
    println!("OK");
    Ok(())
}

fn parse_scope(s: &str) -> Result<Scope> {
    Scope::parse(s).with_context(|| format!("unknown scope '{s}' (close, all, whitelist, local, local+whitelist)"))
}

fn parse_local_time(s: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M").context("time format is YYYY-MM-DDTHH:MM")?;
    naive
        .and_local_timezone(chrono::Local)
        .earliest()
        .map(|t| t.with_timezone(&chrono::Utc))
        .context("that local time does not exist (DST gap)")
}

fn print_status() -> Result<()> {
    let Response::Status(s) = call_ok(&Request::Status)? else { bail!("unexpected reply") };
    let yn = |v: Option<bool>| match v {
        Some(true) => "open",
        Some(false) => "-",
        None => "mixed/n.a.",
    };
    println!("RdpGuard v{}   port {}{}", s.version, s.rdp.port, if s.rdp.port_fallback { " (fallback!)" } else { "" });
    if s.lockdown {
        println!("*** EMERGENCY LOCKDOWN ***");
    }
    println!("  all:              {}", yn(s.rdp.open_for_all));
    println!("  local:            {}", yn(s.rdp.open_for_local));
    println!("  whitelist:        {}", yn(s.rdp.open_for_whitelist));
    println!("  local+whitelist:  {}", yn(s.rdp.open_for_local_and_whitelist));
    println!("  always-on:        {}", yn(s.rdp.open_for_always_on));
    println!("default scope: {}   active bans: {}", s.default_scope.short_name(), s.active_bans);
    if let Some(t) = s.task.filter(|t| t.has_pending()) {
        let local = |d: chrono::DateTime<chrono::Utc>| d.with_timezone(&chrono::Local).format("%F %T");
        match t.next_task.as_deref() {
            Some(n) if t.state != rdpguard_core::model::TaskState::InQueue => {
                println!("window open: {} until {}", t.action.short_name(), local(n.date))
            }
            Some(n) => println!("scheduled: {} from {} until {}", t.action.short_name(), local(t.date), local(n.date)),
            None => println!("pending: {} at {}", t.action.short_name(), local(t.date)),
        }
    }
    if let Some(e) = s.error {
        println!("error: {e}");
    }
    Ok(())
}

fn rdp(rest: &[&str]) -> Result<()> {
    use rdpguard_core::rdpconfig::{Encryption, SecurityLayer};
    if rest == ["confirm"] {
        return ok(Request::ConfirmRdpConfig);
    }
    let Response::RdpConfig(v) = call_ok(&Request::RdpConfig)? else { bail!("unexpected reply") };
    let mut c = v.config;
    let on = |s: &str| match s {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => bail!("expected on|off"),
    };
    match rest {
        [] => {
            println!("enabled:    {}\nport:       {}\nnla:        {}\nsecurity:   {:?}\nencryption: {:?}", c.enabled, c.port, c.nla, c.security, c.encryption);
            if !v.policy.is_empty() {
                println!("set by Group Policy: {}", v.policy.join(", "));
            }
            if let Some(t) = v.pending_until {
                println!("UNCONFIRMED: reverts at {} unless you run `rdpguard rdp confirm`", t.with_timezone(&chrono::Local).format("%T"));
            }
            return Ok(());
        }
        [s @ ("on" | "off")] => c.enabled = on(s)?,
        ["port", p] => c.port = p.parse().context("port must be 1-65535")?,
        ["nla", s] => c.nla = on(s)?,
        ["security", s] => {
            c.security = match *s {
                "rdp" => SecurityLayer::Rdp,
                "negotiate" => SecurityLayer::Negotiate,
                "tls" => SecurityLayer::Tls,
                _ => bail!("security rdp|negotiate|tls"),
            }
        }
        ["encryption", s] => {
            c.encryption = match *s {
                "low" => Encryption::Low,
                "client" => Encryption::ClientCompatible,
                "high" => Encryption::High,
                "fips" => Encryption::Fips,
                _ => bail!("encryption low|client|high|fips"),
            }
        }
        _ => bail!("unknown rdp command — run `rdpguard help`"),
    }
    if c == v.config {
        println!("No change.");
        return Ok(());
    }
    if let Response::RdpConfig(v) = call_ok(&Request::SetRdpConfig(c))? {
        match v.pending_until {
            Some(t) => println!(
                "Applied. Run `rdpguard rdp confirm` before {} or it reverts.",
                t.with_timezone(&chrono::Local).format("%T")
            ),
            None => println!("No change."),
        }
    }
    Ok(())
}

fn edit_list(white: bool, rest: &[&str]) -> Result<()> {
    let Response::Lists { white_list, always_on } = call_ok(&Request::GetLists)? else { bail!("unexpected reply") };
    let mut list: Vec<Client> = if white { white_list } else { always_on };
    match rest {
        [] | ["list"] => {
            for c in &list {
                let on = if white { "" } else if c.is_open { " [on]" } else { " [off]" };
                println!("{:<16} {}{on}", c.address, c.name);
            }
            return Ok(());
        }
        ["add", ip, name @ ..] => {
            list.retain(|c| c.address != *ip);
            list.push(Client { address: ip.to_string(), name: name.join(" "), is_open: true });
        }
        ["remove", ip] => {
            let before = list.len();
            list.retain(|c| c.address != *ip);
            if list.len() == before {
                bail!("{ip} is not in the list");
            }
        }
        _ => bail!("usage: whitelist|trusted [list | add <ip> [name] | remove <ip>]"),
    }
    ok(if white { Request::SetWhiteList(list) } else { Request::SetAlwaysOn(list) })
}
