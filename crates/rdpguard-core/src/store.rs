//! JSON persistence. Only the service writes these files (single writer), so one global mutex
//! serializes every read-modify-write. Writes are atomic (temp file + rename).

use crate::model::*;
use anyhow::Result;
use serde::{de::DeserializeOwned, Serialize};
use std::path::Path;
use std::sync::Mutex;

/// Newest-first; the worker only looks at tasks[0], so older history is trimmed.
const MAX_RETAINED_TASKS: usize = 200;

// ponytail: one global lock for all files; per-file locks if contention ever shows up.
static LOCK: Mutex<()> = Mutex::new(());

fn guard() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Missing or corrupt file → default (a corrupt file is quarantined so it is not silently lost).
/// Any other read error (a file held open by antivirus or backup) is retried, then returned as an
/// error, so a read-modify-write never saves over data it could not read.
fn try_load<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    let mut attempt = 0;
    let text = loop {
        match std::fs::read_to_string(path) {
            Ok(t) => break t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(e) if attempt >= 9 => return Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
            Err(_) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    };
    Ok(match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            let q = path.with_extension(format!("corrupt-{}", chrono::Local::now().format("%Y%m%d_%H%M%S")));
            let _ = std::fs::rename(path, &q);
            crate::warn!("{} was unreadable ({e}); moved to {}", path.display(), q.display());
            T::default()
        }
    })
}

/// `try_load` for plain reads: an unreadable file reads as empty (logged). For the firewall that is
/// fail-closed: an empty list narrows access, never widens it.
fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    try_load(path).unwrap_or_else(|e| {
        crate::error!("{e:#}; using an empty value for this read");
        T::default()
    })
}

fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    std::fs::create_dir_all(crate::paths::root())?;
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

// ---- lists ----

pub fn white_list() -> Vec<Client> {
    let _g = guard();
    load(&crate::paths::white_list())
}
pub fn always_on() -> Vec<Client> {
    let _g = guard();
    load(&crate::paths::always_on())
}
pub fn set_white_list(list: &[Client]) -> Result<()> {
    let _g = guard();
    save(&crate::paths::white_list(), &clean(list))
}
pub fn set_always_on(list: &[Client]) -> Result<()> {
    let _g = guard();
    save(&crate::paths::always_on(), &clean(list))
}

/// Trim fields and drop duplicate addresses (first wins). Invalid addresses are kept on disk so the
/// user can see and fix them; the firewall layer filters them out.
fn clean(list: &[Client]) -> Vec<Client> {
    let mut out: Vec<Client> = Vec::new();
    for c in list {
        let c = Client { address: c.address.trim().into(), name: c.name.trim().into(), is_open: c.is_open };
        if !out.iter().any(|o| o.address == c.address) {
            out.push(c);
        }
    }
    out
}

// ---- settings ----

pub fn settings() -> Settings {
    let _g = guard();
    load(&crate::paths::settings())
}
pub fn set_settings(s: &Settings) -> Result<()> {
    let _g = guard();
    save(&crate::paths::settings(), s)
}

/// Configured local range, falling back to the default when invalid (it goes straight into a rule).
pub fn local_range() -> String {
    let r = settings().local_network_range;
    if crate::validate::is_valid_local_range(&r) {
        r.trim().to_string()
    } else {
        crate::DEFAULT_LOCAL_RANGE.to_string()
    }
}

// ---- scope state: the scope the service believes should be active ----

pub const LOCKDOWN: &str = "Lockdown";

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ScopeState {
    #[serde(rename = "Scope")]
    scope: Option<String>,
}

pub fn scope_state() -> Option<String> {
    let _g = guard();
    load::<ScopeState>(&crate::paths::scope_state()).scope
}
pub fn set_scope_state(scope: &str) -> Result<()> {
    let _g = guard();
    save(&crate::paths::scope_state(), &ScopeState { scope: Some(scope.into()) })
}

// ---- tasks ----

pub fn tasks() -> Vec<RdpTask> {
    let _g = guard();
    load(&crate::paths::tasks())
}

pub fn first_task() -> Option<RdpTask> {
    tasks().into_iter().next()
}

fn modify_tasks(f: impl FnOnce(&mut Vec<RdpTask>) -> bool) -> Result<bool> {
    let _g = guard();
    let path = crate::paths::tasks();
    let mut tasks: Vec<RdpTask> = try_load(&path)?;
    let changed = f(&mut tasks);
    if changed {
        save(&path, &tasks)?;
    }
    Ok(changed)
}

/// Newest first: the most recent chain supersedes older ones ("latest intent wins").
pub fn add_task(mut task: RdpTask) -> Result<()> {
    task.state = TaskState::InQueue;
    modify_tasks(|t| {
        t.insert(0, task);
        t.truncate(MAX_RETAINED_TASKS);
        true
    })?;
    Ok(())
}

fn find_mut<'a>(t: &'a mut RdpTask, id: &str) -> Option<&'a mut RdpTask> {
    if t.id == id {
        return Some(t);
    }
    t.next_task.as_deref_mut().and_then(|n| find_mut(n, id))
}

fn set_recursive(t: &mut RdpTask, state: TaskState) {
    t.state = state;
    if let Some(n) = t.next_task.as_deref_mut() {
        set_recursive(n, state);
    }
}

pub fn mark_executed(id: &str) -> Result<bool> {
    modify_tasks(|tasks| {
        tasks.iter_mut().find_map(|t| find_mut(t, id)).map(|t| t.state = TaskState::Executed).is_some()
    })
}

/// Cancels the task and its follow-up legs.
pub fn cancel_task(id: &str) -> Result<bool> {
    modify_tasks(|tasks| {
        tasks
            .iter_mut()
            .find_map(|t| find_mut(t, id))
            .map(|t| set_recursive(t, TaskState::Canceled))
            .is_some()
    })
}

pub fn cancel_all() -> Result<bool> {
    modify_tasks(|tasks| {
        let mut changed = false;
        for t in tasks.iter_mut().filter(|t| t.has_pending()) {
            set_recursive(t, TaskState::Canceled);
            changed = true;
        }
        changed
    })
}

// ---- bans ----

pub fn bans() -> Vec<Ban> {
    let _g = guard();
    load(&crate::paths::bans())
}
/// `bans()` for read-modify-write: fails instead of returning an empty list on a read error.
pub fn bans_checked() -> Result<Vec<Ban>> {
    let _g = guard();
    try_load(&crate::paths::bans())
}
pub fn set_bans(bans: &[Ban]) -> Result<()> {
    let _g = guard();
    save(&crate::paths::bans(), &bans)
}

// ---- policy values written by RdpGuard ----

pub fn owned_policy() -> Vec<String> {
    let _g = guard();
    load(&crate::paths::owned_policy())
}
pub fn set_owned_policy(names: &[String]) -> Result<()> {
    let _g = guard();
    save(&crate::paths::owned_policy(), &names)
}

// ---- remote control over SSH ----

pub fn remote_access() -> bool {
    let _g = guard();
    load(&crate::paths::remote_access())
}
pub fn set_remote_access(on: bool) -> Result<()> {
    let _g = guard();
    save(&crate::paths::remote_access(), &on)
}

// ---- unconfirmed RDP settings ----

pub fn rdp_pending() -> Option<crate::rdpconfig::RdpPending> {
    let _g = guard();
    load(&crate::paths::rdp_pending())
}
pub fn set_rdp_pending(p: Option<&crate::rdpconfig::RdpPending>) -> Result<()> {
    let _g = guard();
    match p {
        Some(p) => save(&crate::paths::rdp_pending(), p),
        None => match std::fs::remove_file(crate::paths::rdp_pending()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn try_load_missing_is_empty_but_read_errors_fail() {
        let dir = std::env::temp_dir().join(format!("rdpguard-store-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing: Vec<Client> = try_load(&dir.join("nope.json")).expect("missing file reads as empty");
        assert!(missing.is_empty());
        // A directory cannot be read as a file: a real read error, which must not become "empty".
        assert!(try_load::<Vec<Client>>(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    use super::*;
    use chrono::Utc;

    #[test]
    fn task_tree_ops() {
        let mut open = RdpTask::new(Utc::now(), Scope::WhiteList);
        let close = RdpTask::new(Utc::now(), Scope::CloseRdp);
        let close_id = close.id.clone();
        open.next_task = Some(Box::new(close));
        let mut list = [open];

        assert!(find_mut(&mut list[0], &close_id).is_some());
        set_recursive(&mut list[0], TaskState::Canceled);
        assert!(!list[0].has_pending());
    }

    #[test]
    fn clean_dedupes_and_trims() {
        let l = clean(&[
            Client { address: " 1.1.1.1 ".into(), name: "a".into(), is_open: true },
            Client { address: "1.1.1.1".into(), name: "b".into(), is_open: false },
        ]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].address, "1.1.1.1");
        assert_eq!(l[0].name, "a");
    }

    #[test]
    fn task_json_roundtrip_uses_names() {
        let t = RdpTask::new(Utc::now(), Scope::LocalComputers);
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains("\"Action\":\"LocalComputers\""));
        assert!(json.contains("\"State\":\"InQueue\""));
        assert_eq!(serde_json::from_str::<RdpTask>(&json).unwrap(), t);
    }
}
