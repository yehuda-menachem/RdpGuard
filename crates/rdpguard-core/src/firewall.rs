//! Windows Firewall control through COM (HNetCfg.FwPolicy2).
//!
//! RdpGuard does not add its own allow rule: it rewrites the RemoteAddresses / Enabled of the existing
//! inbound RDP rules (matched by the registry RDP port, or the built-in "Remote Desktop" group).
//! Brute-force bans live in one separate block rule, which Windows evaluates before allow rules.

use crate::model::{Client, RdpState, RuleInfo, Scope};
use crate::store;
use crate::validate::{ban_target, is_valid_ipv4};
use anyhow::{bail, Context, Result};
use std::sync::Mutex;
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_DISPATCH};

pub const BLOCK_RULE_NAME: &str = "RdpGuard - Brute-force block";
const SSH_ALLOW_RULE: &str = "RdpGuard - SSH from the home network";
const SSH_BLOCK_RULE: &str = "RdpGuard - SSH block everyone else";
const HOST_MASK: &str = "/255.255.255.255";
const PROTO_TCP: i32 = 6;
const PROTO_UDP: i32 = 17;
const PROTO_ANY: i32 = 256;

struct FwState {
    /// The scope applied by this process, in case it could not be persisted. None = none yet.
    applied: Option<Scope>,
    port_fallback: bool,
    /// RemoteAddresses as Windows reports them after our last write; `enforce` compares against this
    /// because Windows rewrites what it is given. None = not written yet, or the write failed.
    written: Option<String>,
}

// Serializes every firewall mutation AND its scope-state write, so "change rules + persist" is atomic.
// ponytail: one global lock; the firewall is a machine-global resource anyway.
static FW: Mutex<FwState> = Mutex::new(FwState { applied: None, port_fallback: false, written: None });

fn lock() -> std::sync::MutexGuard<'static, FwState> {
    FW.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- pure logic (unit-tested)

/// A matched rule's relevant fields, decoupled from COM.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleView {
    pub enabled: bool,
    pub remote: String,
}

/// An enabled rule that is not what we wrote. `written` None = lockdown, where no rule may be enabled.
/// A disabled rule lets nobody in, so it is left alone (Windows disables them when RDP is turned off).
fn drifted(rule: &RuleView, written: Option<&str>) -> bool {
    rule.enabled && written != Some(rule.remote.as_str())
}

fn hosts<'a>(list: impl IntoIterator<Item = &'a Client>) -> Vec<String> {
    list.into_iter().filter(|c| is_valid_ipv4(&c.address)).map(|c| format!("{}{HOST_MASK}", c.address.trim())).collect()
}

/// RemoteAddresses for a scope. Localhost is always appended: an EMPTY RemoteAddresses means "*" to
/// the firewall, so the localhost entry guarantees a restricted scope can never become open-to-all.
pub fn remote_addresses(scope: Scope, white: &[Client], always_on: &[Client], local_range: &str) -> String {
    if scope == Scope::RemoteSystems {
        return "*".into();
    }
    let mut parts: Vec<String> = Vec::new();
    if matches!(scope, Scope::LocalComputers | Scope::LocalComputersAndWhiteList) {
        parts.push(local_range.to_string());
    }
    if matches!(scope, Scope::WhiteList | Scope::LocalComputersAndWhiteList) {
        parts.extend(hosts(white));
    }
    parts.extend(hosts(always_on.iter().filter(|c| c.is_open)));
    parts.push(format!("127.0.0.1{HOST_MASK}"));
    parts.join(",")
}

fn split(remote: &str) -> Vec<&str> {
    if remote == "*" {
        return vec![];
    }
    remote.split(',').map(str::trim).filter(|s| !s.is_empty()).collect()
}

/// Some(v) when every rule agrees, None when mixed.
/// The forms Windows may store a local range in: as typed, a prefix turned into a dotted mask (also
/// on the network address), and a single address as a host entry. Matched as whole list entries,
/// never as substrings ("10.1.1.1" must not match "10.1.1.10").
fn range_forms(range: &str) -> Vec<String> {
    use std::net::Ipv4Addr;
    let r = range.trim();
    let mut out = vec![r.to_string()];
    if let Some((ip, suffix)) = r.split_once('/') {
        let mask = match suffix.parse::<u8>() {
            Ok(p) if p <= 32 => Some(Ipv4Addr::from(u32::MAX.checked_shl(32 - u32::from(p)).unwrap_or(0))),
            _ => suffix.parse::<Ipv4Addr>().ok(),
        };
        if let (Ok(ip), Some(m)) = (ip.parse::<Ipv4Addr>(), mask) {
            out.push(format!("{ip}/{m}"));
            out.push(format!("{}/{m}", Ipv4Addr::from(u32::from(ip) & u32::from(m))));
        }
    } else if !r.contains('-') {
        out.push(format!("{r}{HOST_MASK}"));
    }
    out
}

fn has_range(remote: &str, forms: &[String]) -> bool {
    split(remote).iter().any(|e| forms.iter().any(|f| f == e))
}

fn consistent(rules: &[RuleView], cond: impl Fn(&RuleView) -> bool) -> Option<bool> {
    let any_true = rules.iter().any(&cond);
    let any_false = rules.iter().any(|r| !cond(r));
    if any_true && any_false {
        None
    } else {
        Some(any_true)
    }
}

/// The tri-state summary the UI shows. Mirrors the original detection rules
/// (including "*" counting as open for every scope).
pub fn compute_state(rules: &[RuleView], white: &[Client], always_on: &[Client], local_range: &str) -> RdpState {
    let white = hosts(white);
    let always = hosts(always_on.iter().filter(|c| c.is_open));
    let mut st = RdpState { has_whitelist: !white.is_empty(), has_always_on: !always.is_empty(), ..Default::default() };
    if rules.is_empty() {
        return st;
    }
    st.is_role_active = consistent(rules, |r| r.enabled);
    if st.is_role_active == Some(false) {
        for f in [
            &mut st.open_for_all,
            &mut st.open_for_local,
            &mut st.open_for_whitelist,
            &mut st.open_for_local_and_whitelist,
            &mut st.open_for_always_on,
        ] {
            *f = Some(false);
        }
        return st;
    }
    let contains_all = |expected: &[String]| {
        let expected = expected.to_vec();
        move |r: &RuleView| r.remote == "*" || expected.iter().all(|e| split(&r.remote).contains(&e.as_str()))
    };
    st.open_for_all = consistent(rules, |r| r.remote == "*");
    let local = range_forms(local_range);
    st.open_for_local = consistent(rules, |r| r.remote == "*" || has_range(&r.remote, &local));
    st.open_for_whitelist = if white.is_empty() { None } else { consistent(rules, contains_all(&white)) };
    let has_white = contains_all(&white);
    st.open_for_local_and_whitelist = consistent(rules, |r| r.remote == "*" || (has_white(r) && has_range(&r.remote, &local)));
    st.open_for_always_on = if always.is_empty() { None } else { consistent(rules, contains_all(&always)) };
    st
}

// ---------------------------------------------------------------- COM plumbing

/// Joins this thread to the COM multithreaded apartment. Never uninitialized: an earlier RAII guard
/// ran CoUninitialize while rule interfaces from the same call were still alive (bindings drop in
/// reverse order), which crashed the service with an access violation. COM is torn down with the
/// thread; repeated calls on one thread just return S_FALSE.
// ponytail: one MTA join per thread, never undone; fine for our short-lived request threads.
struct Com;
impl Com {
    fn init() -> Result<Com> {
        // SAFETY: plain COM init for this thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().context("CoInitializeEx")?;
        Ok(Com)
    }
}

fn policy() -> Result<INetFwPolicy2> {
    // SAFETY: standard in-proc COM activation of the firewall policy object.
    unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
        .context("Windows Firewall COM API (HNetCfg.FwPolicy2) is not available")
}

fn all_rules(policy: &INetFwPolicy2) -> Result<Vec<INetFwRule>> {
    let mut out = Vec::new();
    // SAFETY: COM calls on valid interfaces; each VARIANT is cleared after its IDispatch is cloned out.
    unsafe {
        let en: IEnumVARIANT = policy.Rules()?._NewEnum()?.cast()?;
        loop {
            let mut var = [VARIANT::default()];
            let mut fetched = 0u32;
            let hr = en.Next(&mut var, &mut fetched);
            if hr.is_err() || fetched == 0 {
                break;
            }
            let v = &var[0].Anonymous.Anonymous;
            if v.vt == VT_DISPATCH {
                if let Some(disp) = (*v.Anonymous.pdispVal).clone() {
                    if let Ok(rule) = disp.cast::<INetFwRule>() {
                        out.push(rule);
                    }
                }
            }
            let _ = VariantClear(&mut var[0]);
        }
    }
    Ok(out)
}

fn s(r: windows::core::Result<BSTR>) -> String {
    r.map(|b| String::from_utf16_lossy(&b)).unwrap_or_default()
}

fn is_rdp_rule(rule: &INetFwRule, port: u16) -> bool {
    // SAFETY: read-only property getters on a valid rule.
    unsafe {
        if rule.Direction().ok() != Some(NET_FW_RULE_DIR_IN) {
            return false;
        }
        // Only allow rules: a user's own block rule on the RDP port must never be enabled and given
        // the allow scope (that would block the very addresses meant to get in).
        if rule.Action().ok() != Some(NET_FW_ACTION_ALLOW) {
            return false;
        }
        if s(rule.Name()) == BLOCK_RULE_NAME {
            return false;
        }
        let proto = rule.Protocol().unwrap_or(-1);
        if proto != PROTO_TCP && proto != PROTO_UDP {
            return false;
        }
        let port = port.to_string();
        if s(rule.LocalPorts()).split(',').any(|p| p.trim() == port) {
            return true;
        }
        let g = s(rule.Grouping());
        let grouped = g.to_ascii_lowercase().contains("remote desktop")
            || g.eq_ignore_ascii_case("@FirewallAPI.dll,-28791")
            || g.eq_ignore_ascii_case("@FirewallAPI.dll,-28752");
        grouped && s(rule.ApplicationName()).to_ascii_lowercase().ends_with("svchost.exe")
    }
}

fn view(rule: &INetFwRule) -> RuleView {
    // SAFETY: read-only getters.
    unsafe { RuleView { enabled: rule.Enabled().map(|b| b.as_bool()).unwrap_or(false), remote: s(rule.RemoteAddresses()) } }
}

fn resolve_port(st: &mut FwState) -> u16 {
    match crate::sessions::rdp_port() {
        Some(p) => {
            if st.port_fallback {
                crate::info!("RDP port resolved from registry: {p}");
            }
            st.port_fallback = false;
            p
        }
        None => {
            if !st.port_fallback {
                crate::warn!("Could not read the RDP port from the registry; falling back to {}", crate::DEFAULT_RDP_PORT);
            }
            st.port_fallback = true;
            crate::DEFAULT_RDP_PORT
        }
    }
}

fn matched_rules(st: &mut FwState) -> Result<(u16, Vec<INetFwRule>, Com)> {
    let port = resolve_port(st);
    let com = Com::init()?;
    let rules = all_rules(&policy()?)?.into_iter().filter(|r| is_rdp_rule(r, port)).collect();
    Ok((port, rules, com))
}

fn summarize(st: &FwState, port: u16, rules: &[INetFwRule]) -> RdpState {
    let views: Vec<RuleView> = rules.iter().map(view).collect();
    let mut state = compute_state(&views, &store::white_list(), &store::always_on(), &store::local_range());
    state.port = port;
    state.port_fallback = st.port_fallback;
    state
}

/// Run `f` on every matched RDP rule and return the resulting state. Errors when no rule matches.
fn on_rdp_rules(st: &mut FwState, f: impl Fn(&INetFwRule) -> Result<()>) -> Result<RdpState> {
    let (port, rules, _com) = matched_rules(st)?;
    if rules.is_empty() {
        bail!("No inbound RDP firewall rule found (port {port}). Enable Remote Desktop first.");
    }
    for r in &rules {
        f(r)?;
    }
    Ok(summarize(st, port, &rules))
}

fn set_scope_rules(st: &mut FwState, scope: Scope) -> Result<RdpState> {
    let remote = scope_remote(scope);
    st.written = None;
    // SAFETY: setters on valid rules with owned BSTRs.
    let state = on_rdp_rules(st, |r| unsafe {
        r.SetEnabled(VARIANT_TRUE)?;
        r.SetRemoteAddresses(&remote)?;
        Ok(())
    })?;
    // Read back through fresh rule objects: that is the form later reads will see.
    let (_, rules, _com) = matched_rules(st)?;
    st.written = rules.first().map(|r| view(r).remote);
    Ok(state)
}

fn scope_remote(scope: Scope) -> BSTR {
    BSTR::from(remote_addresses(scope, &store::white_list(), &store::always_on(), &store::local_range()))
}

// ---------------------------------------------------------------- public API

/// Apply `scope` now and persist it as the active scope.
pub fn apply(scope: Scope) -> Result<RdpState> {
    let mut st = lock();
    apply_locked(&mut st, scope)
}

fn apply_locked(st: &mut FwState, scope: Scope) -> Result<RdpState> {
    if scope == Scope::WhiteList && hosts(&store::white_list()).is_empty() {
        crate::warn!("WhiteList scope applied with an empty whitelist: RDP is limited to always-on + localhost");
    }
    let state = set_scope_rules(st, scope)?;
    st.applied = Some(scope);
    if let Err(e) = store::set_scope_state(&format!("{scope:?}")) {
        crate::warn!("Failed to persist scope state '{scope:?}': {e:#}");
    }
    crate::info!("RDP scope applied: {scope:?}");
    Ok(state)
}

/// Apply unless an emergency lockdown is in force (checked atomically). Ok(false) = locked down.
pub fn apply_unless_lockdown(scope: Scope) -> Result<bool> {
    let mut st = lock();
    if is_lockdown() {
        return Ok(false);
    }
    apply_locked(&mut st, scope)?;
    Ok(true)
}

/// Emergency: persist the lockdown, then disable every RDP rule (even the always-on list). Persisted
/// first, so if a rule refuses the change `enforce` keeps retrying instead of leaving RDP open.
pub fn lockdown() -> Result<RdpState> {
    let mut st = lock();
    lockdown_locked(&mut st)
}

fn lockdown_locked(st: &mut FwState) -> Result<RdpState> {
    let saved = store::set_scope_state(store::LOCKDOWN);
    // One failing rule must not keep the others open.
    let failed = std::cell::RefCell::new(None);
    let state = on_rdp_rules(st, |r| {
        // SAFETY: setter on a valid rule.
        if let Err(e) = unsafe { r.SetEnabled(VARIANT_FALSE) } {
            *failed.borrow_mut() = Some(e);
        }
        Ok(())
    })?;
    if let Some(e) = failed.into_inner() {
        return Err(anyhow::Error::new(e).context("disabling an RDP firewall rule"));
    }
    saved.context("saving the lockdown state")?;
    crate::warn!("EMERGENCY LOCKDOWN: all RDP firewall rules disabled");
    Ok(state)
}

pub fn is_lockdown() -> bool {
    store::scope_state().as_deref() == Some(store::LOCKDOWN)
}

/// The scope in force, or None on a fresh install: until a scope is chosen the rules are not ours,
/// and nothing may guess one (a guess could open RDP, or lock a remote user out).
fn current_scope(persisted: Option<&str>, applied: Option<Scope>) -> Option<Scope> {
    persisted.and_then(parse_scope).or(applied)
}

/// Re-apply the current scope (after a list or local-range edit). Lockdown is re-asserted, never
/// lifted. Does nothing when no scope was ever applied.
pub fn reapply_current() -> Result<()> {
    reapply_or(None)
}

/// Remote Desktop was just turned on: apply the current scope, or the default one if none was chosen.
pub fn apply_after_enable() -> Result<()> {
    reapply_or(Some(store::settings().default_state))
}

fn reapply_or(fallback: Option<Scope>) -> Result<()> {
    let mut st = lock();
    let persisted = store::scope_state();
    if persisted.as_deref() == Some(store::LOCKDOWN) {
        return lockdown_locked(&mut st).map(|_| ());
    }
    match current_scope(persisted.as_deref(), st.applied).or(fallback) {
        Some(scope) => apply_locked(&mut st, scope).map(|_| ()),
        None => {
            crate::info!("No RDP scope was applied yet; the firewall rules are left as they are");
            Ok(())
        }
    }
}

/// Restore the persisted steady scope at startup. No-op on a fresh install. Ok(true) if applied.
pub fn restore_persisted() -> Result<bool> {
    let mut st = lock();
    match store::scope_state() {
        None => Ok(false),
        Some(s) if s == store::LOCKDOWN => lockdown_locked(&mut st).map(|_| true),
        Some(s) => match parse_scope(&s) {
            Some(scope) => apply_locked(&mut st, scope).map(|_| true),
            None => {
                crate::warn!("Unrecognized persisted scope '{s}'; not restoring");
                Ok(false)
            }
        },
    }
}

/// Put the persisted scope (or lockdown) back when something else changed the RDP rules: Windows
/// Settings, another tool, a script. Ok(true) = a change was found and undone.
pub fn enforce() -> Result<bool> {
    let mut st = lock();
    let Some(persisted) = store::scope_state() else { return Ok(false) };
    if persisted == store::LOCKDOWN {
        let (_, rules, _com) = matched_rules(&mut st)?;
        if !rules.iter().any(|r| drifted(&view(r), None)) {
            return Ok(false);
        }
        return lockdown_locked(&mut st).map(|_| true);
    }
    let Some(scope) = parse_scope(&persisted) else { return Ok(false) };
    let Some(written) = st.written.clone() else {
        // Our own last write failed or never happened: finish it. Not a foreign change.
        return apply_locked(&mut st, scope).map(|_| false);
    };
    let (_, rules, _com) = matched_rules(&mut st)?;
    let remote = scope_remote(scope);
    let (mut fixed, mut failed) = (false, None);
    for r in rules.iter().filter(|r| drifted(&view(r), Some(&written))) {
        // One failing rule must not keep the others open.
        // SAFETY: setter on a valid rule with an owned BSTR.
        match unsafe { r.SetRemoteAddresses(&remote) } {
            Ok(()) => fixed = true,
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) => Err(anyhow::Error::new(e).context("restoring an RDP firewall rule")),
        None => Ok(fixed),
    }
}

/// Fail-safe on a controlled stop: keep a lockdown locked, otherwise narrow RDP to the always-on list
/// WITHOUT overwriting the persisted intent (so the next start can restore an in-progress window).
/// Ok(false) = no scope was ever applied, so there is nothing of ours to narrow.
pub fn revert_for_shutdown() -> Result<bool> {
    let mut st = lock();
    match store::scope_state() {
        Some(s) if s == store::LOCKDOWN => lockdown_locked(&mut st)?,
        None if st.applied.is_none() => return Ok(false),
        _ => set_scope_rules(&mut st, Scope::CloseRdp)?,
    };
    Ok(true)
}

fn parse_scope(s: &str) -> Option<Scope> {
    serde_json::from_value(serde_json::Value::String(s.into())).ok()
}

/// Read-only refresh of the live state.
pub fn state() -> Result<RdpState> {
    let mut st = lock();
    on_rdp_rules(&mut st, |_| Ok(()))
}

/// Matched rules + state for the diagnostics view (no error when nothing matches).
pub fn rules_info() -> Result<(RdpState, Vec<RuleInfo>)> {
    let mut st = lock();
    let (port, rules, _com) = matched_rules(&mut st)?;
    // SAFETY: read-only getters.
    let infos = rules
        .iter()
        .map(|r| unsafe {
            RuleInfo {
                name: s(r.Name()),
                enabled: r.Enabled().map(|b| b.as_bool()).unwrap_or(false),
                protocol: match r.Protocol().unwrap_or(-1) {
                    PROTO_TCP => "TCP".into(),
                    PROTO_UDP => "UDP".into(),
                    p => p.to_string(),
                },
                local_ports: s(r.LocalPorts()),
                remote_addresses: s(r.RemoteAddresses()),
                grouping: s(r.Grouping()),
            }
        })
        .collect();
    Ok((summarize(&st, port, &rules), infos))
}

/// Make the brute-force block rule match exactly `ips` (all protocols, inbound). An empty list REMOVES
/// the rule: a block rule with no addresses would mean "block everyone".
/// Swap `old` for `new` in a LocalPorts list ("3389", "3389,3390", "*").
pub fn swap_port(list: &str, old: u16, new: u16) -> String {
    let (old, new) = (old.to_string(), new.to_string());
    list.split(',').map(|p| if p.trim() == old { new.as_str() } else { p.trim() }).collect::<Vec<_>>().join(",")
}

/// Point every inbound RDP rule bound to port `old` at `new` (TCP and UDP). Returns how many changed.
pub fn retarget_port(old: u16, new: u16) -> Result<usize> {
    let _st = lock();
    let _com = Com::init()?;
    let mut n = 0;
    for r in all_rules(&policy()?)?.into_iter().filter(|r| is_rdp_rule(r, old)) {
        // SAFETY: getter/setter on a valid rule with an owned BSTR.
        unsafe {
            let ports = s(r.LocalPorts());
            let swapped = swap_port(&ports, old, new);
            if swapped != ports {
                r.SetLocalPorts(&BSTR::from(swapped))?;
                n += 1;
            }
        }
    }
    crate::info!("Moved {n} RDP firewall rule(s) from port {old} to {new}");
    Ok(n)
}

pub fn set_block_list(ips: &[String]) -> Result<()> {
    let _st = lock();
    let _com = Com::init()?;
    let policy = policy()?;
    let name = BSTR::from(BLOCK_RULE_NAME);
    let valid: Vec<String> =
        ips.iter().filter_map(|ip| ban_target(ip)).map(|t| if t.contains('/') { t } else { t + HOST_MASK }).collect();
    // SAFETY: COM calls on valid interfaces with owned BSTRs.
    unsafe {
        let rules = policy.Rules()?;
        let existing = rules.Item(&name).ok();
        if valid.is_empty() {
            if existing.is_some() {
                rules.Remove(&name)?;
            }
            return Ok(());
        }
        let remote = BSTR::from(valid.join(","));
        match existing {
            Some(rule) => {
                rule.SetRemoteAddresses(&remote)?;
                rule.SetEnabled(VARIANT_TRUE)?;
            }
            None => {
                let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
                r.SetName(&name)?;
                r.SetDescription(&BSTR::from("IPs banned by RdpGuard brute-force protection"))?;
                r.SetDirection(NET_FW_RULE_DIR_IN)?;
                r.SetAction(NET_FW_ACTION_BLOCK)?;
                r.SetProtocol(PROTO_ANY)?;
                r.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
                r.SetRemoteAddresses(&remote)?;
                r.SetEnabled(VARIANT_TRUE)?;
                rules.Add(&r)?;
            }
        }
    }
    Ok(())
}

/// What the two SSH rules looked like right after our last write.
static SSH_WRITTEN: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Create or repair the SSH rule pair for `(ports, allowed addresses, blocked addresses)`; None
/// removes both. Does nothing when the rules are still as last written for the same values.
pub fn set_ssh_rules(want: Option<(&str, &str, &str)>) -> Result<()> {
    let _st = lock();
    let mut written = SSH_WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let _com = Com::init()?;
    // SAFETY: COM calls on valid interfaces with owned BSTRs.
    unsafe {
        let rules = policy()?.Rules()?;
        let Some((ports, allow, block)) = want else {
            *written = None;
            for name in [SSH_ALLOW_RULE, SSH_BLOCK_RULE] {
                let name = BSTR::from(name);
                if rules.Item(&name).is_ok() {
                    rules.Remove(&name)?;
                }
            }
            return Ok(());
        };
        let snapshot = || -> Vec<String> {
            let mut out = vec![format!("{want:?}")];
            for name in [SSH_BLOCK_RULE, SSH_ALLOW_RULE] {
                out.push(rules.Item(&BSTR::from(name)).map_or(String::new(), |r| {
                    let (on, action, dir) = (r.Enabled().is_ok_and(|b| b.as_bool()), r.Action().ok(), r.Direction().ok());
                    format!("{on} {action:?} {dir:?} {:?} {} {}", r.Protocol(), s(r.LocalPorts()), s(r.RemoteAddresses()))
                }));
            }
            out
        };
        if written.as_ref() == Some(&snapshot()) {
            return Ok(());
        }
        *written = None;
        // Block first, so the port is never open wider than it should be.
        for (name, action, remote) in [(SSH_BLOCK_RULE, NET_FW_ACTION_BLOCK, block), (SSH_ALLOW_RULE, NET_FW_ACTION_ALLOW, allow)] {
            let name = BSTR::from(name);
            let existing = rules.Item(&name).ok();
            let is_new = existing.is_none();
            let r: INetFwRule = match existing {
                Some(r) => r,
                None => CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?,
            };
            r.SetName(&name)?;
            r.SetDescription(&BSTR::from("Limits remote control over SSH to the home network"))?;
            r.SetDirection(NET_FW_RULE_DIR_IN)?;
            r.SetAction(action)?;
            r.SetProtocol(PROTO_TCP)?;
            r.SetLocalPorts(&BSTR::from(ports))?;
            r.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
            r.SetRemoteAddresses(&BSTR::from(remote))?;
            r.SetEnabled(VARIANT_TRUE)?;
            if is_new {
                rules.Add(&r)?;
            }
        }
        *written = Some(snapshot());
    }
    crate::info!("SSH firewall rules written");
    Ok(())
}

/// Would Windows take this RemoteAddresses list? Checked on a rule object that is never added.
#[cfg(test)]
pub fn check_addresses(list: &str) -> Result<()> {
    let _com = Com::init()?;
    // SAFETY: COM calls on a fresh, detached rule object.
    unsafe {
        let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        Ok(r.SetRemoteAddresses(&BSTR::from(list))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_range_matches_windows_forms_only_whole() {
        let f = range_forms("10.0.0.0/8");
        assert!(has_range("1.2.3.4/255.255.255.255,10.0.0.0/255.0.0.0", &f));
        assert!(has_range("10.1.2.3/255.0.0.0", &range_forms("10.1.2.3/8")));
        assert!(has_range("10.0.0.0/255.0.0.0", &range_forms("10.1.2.3/8")));
        assert!(has_range("10.1.1.1/255.255.255.255", &range_forms("10.1.1.1")));
        assert!(!has_range("10.1.1.10/255.255.255.255", &range_forms("10.1.1.1")));
        assert!(has_range("192.168.0.0-192.168.255.255", &range_forms("192.168.0.0-192.168.255.255")));
        assert!(has_range("0.0.0.0/0.0.0.0", &range_forms("0.0.0.0/0")));
    }

    #[test]
    fn no_scope_is_guessed_before_one_was_chosen() {
        assert_eq!(current_scope(None, None), None);
        assert_eq!(current_scope(Some("garbage"), None), None);
        assert_eq!(current_scope(Some("CloseRdp"), Some(Scope::RemoteSystems)), Some(Scope::CloseRdp));
        assert_eq!(current_scope(None, Some(Scope::WhiteList)), Some(Scope::WhiteList), "persisting failed");
    }

    #[test]
    fn swaps_only_the_old_port() {
        assert_eq!(swap_port("3389", 3389, 4000), "4000");
        assert_eq!(swap_port("3389, 3390", 3389, 4000), "4000,3390");
        assert_eq!(swap_port("33890", 3389, 4000), "33890");
        assert_eq!(swap_port("*", 3389, 4000), "*");
    }

    fn c(addr: &str, open: bool) -> Client {
        Client { address: addr.into(), name: String::new(), is_open: open }
    }
    const LR: &str = "192.168.0.0-192.168.255.255";

    #[test]
    fn remote_addresses_per_scope() {
        let wl = [c("1.1.1.1", false), c("bad,*", false)];
        let ao = [c("2.2.2.2", true), c("3.3.3.3", false)];
        assert_eq!(remote_addresses(Scope::RemoteSystems, &wl, &ao, LR), "*");
        assert_eq!(remote_addresses(Scope::CloseRdp, &wl, &ao, LR), "2.2.2.2/255.255.255.255,127.0.0.1/255.255.255.255");
        assert_eq!(
            remote_addresses(Scope::WhiteList, &wl, &ao, LR),
            "1.1.1.1/255.255.255.255,2.2.2.2/255.255.255.255,127.0.0.1/255.255.255.255"
        );
        assert_eq!(
            remote_addresses(Scope::LocalComputers, &wl, &ao, LR),
            format!("{LR},2.2.2.2/255.255.255.255,127.0.0.1/255.255.255.255")
        );
        assert_eq!(
            remote_addresses(Scope::LocalComputersAndWhiteList, &wl, &ao, LR),
            format!("{LR},1.1.1.1/255.255.255.255,2.2.2.2/255.255.255.255,127.0.0.1/255.255.255.255")
        );
    }

    #[test]
    fn drift_is_an_enabled_rule_we_did_not_write() {
        let rv = |enabled, remote: &str| RuleView { enabled, remote: remote.into() };
        assert!(!drifted(&rv(true, "1.1.1.1"), Some("1.1.1.1")));
        assert!(drifted(&rv(true, "*"), Some("1.1.1.1")));
        assert!(!drifted(&rv(false, "*"), Some("1.1.1.1")));
        assert!(drifted(&rv(true, "1.1.1.1"), None), "lockdown: nothing may be enabled");
        assert!(!drifted(&rv(false, "*"), None));
    }

    /// Windows itself accepts the mixed list the block rule uses (the rule object is never added).
    #[test]
    fn windows_accepts_ipv4_and_ipv6_in_one_rule() {
        let _com = Com::init().unwrap();
        // SAFETY: COM calls on a fresh, detached rule object.
        unsafe {
            let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER).unwrap();
            r.SetRemoteAddresses(&BSTR::from("203.0.113.7/255.255.255.255,2001:db8:1:2::/64")).unwrap();
            let back = s(r.RemoteAddresses());
            assert!(back.contains("203.0.113.7") && back.contains("2001:db8:1:2::/64"), "{back}");
        }
    }

    #[test]
    fn restricted_scope_is_never_empty() {
        for sc in Scope::ALL {
            assert!(!remote_addresses(sc, &[], &[], LR).is_empty());
        }
    }

    #[test]
    fn state_detection() {
        let wl = [c("1.1.1.1", false)];
        let ao = [c("2.2.2.2", true)];
        let rv = |remote: &str| RuleView { enabled: true, remote: remote.into() };

        let st = compute_state(&[rv(&remote_addresses(Scope::WhiteList, &wl, &ao, LR))], &wl, &ao, LR);
        assert_eq!(st.open_for_whitelist, Some(true));
        assert_eq!(st.open_for_all, Some(false));
        assert_eq!(st.open_for_local, Some(false));
        assert_eq!(st.open_for_always_on, Some(true));

        let st = compute_state(&[rv("*"), rv("127.0.0.1/255.255.255.255")], &wl, &ao, LR);
        assert_eq!(st.open_for_all, None, "rules disagree → mixed");

        let off = RuleView { enabled: false, remote: "*".into() };
        let st = compute_state(&[off], &wl, &ao, LR);
        assert_eq!(st.is_role_active, Some(false));
        assert_eq!(st.open_for_all, Some(false));

        let st = compute_state(&[rv("*")], &[], &[], LR);
        assert_eq!(st.open_for_whitelist, None, "empty list → not applicable");
        assert!(!st.has_whitelist);
    }
}

#[cfg(test)]
mod live {
    /// Reads the real firewall (read-only). Run: cargo test -p rdpguard-core live_read -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_read() {
        // The exact public paths the service uses (read-only): these crashed before the COM fix.
        for _ in 0..3 {
            let (state, rules) = super::rules_info().expect("rules_info");
            assert!(!rules.is_empty(), "no RDP rule matched");
            println!("{state:?}\n{} rules", rules.len());
        }
    }
}
