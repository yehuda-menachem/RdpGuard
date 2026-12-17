//! The app's own error journal: every failed service call from this UI, kept in memory for the Logs
//! screen and appended to `%ProgramData%\RdpGuard\Logs\ui-errors.log`, so it survives a restart.
//! Only the request name is recorded, never its arguments (SaveSettings carries the Telegram token).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const KEEP: usize = 300;
const MAX_FILE: u64 = 1024 * 1024;

static LINES: Mutex<Option<Vec<String>>> = Mutex::new(None);

fn file() -> PathBuf {
    rdpguard_core::paths::logs().join("ui-errors.log")
}

fn persist() -> bool {
    !super::demo::enabled()
}

/// Run `f` on the journal, loading the file's tail on first use (and trimming an oversized file).
fn with<R>(f: impl FnOnce(&mut Vec<String>) -> R) -> R {
    let mut guard = LINES.lock().unwrap_or_else(|p| p.into_inner());
    let lines = guard.get_or_insert_with(|| {
        if !persist() {
            return Vec::new();
        }
        let text = fs::read_to_string(file()).unwrap_or_default();
        let all: Vec<String> = text.lines().map(str::to_string).collect();
        let tail = all[all.len().saturating_sub(KEEP)..].to_vec();
        // ponytail: trimmed once per launch; a single session writing >1 MB of errors just grows until next start.
        if fs::metadata(file()).is_ok_and(|m| m.len() > MAX_FILE) {
            let _ = fs::write(file(), tail.join("\n") + "\n");
        }
        tail
    });
    f(lines)
}

/// Record one failed request. `cmd` is the request name only.
pub fn record(cmd: &str, err: &str) {
    let line = format!(
        "{} [ERROR] {cmd}: {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        err.replace(['\r', '\n'], " ")
    );
    with(|lines| {
        lines.push(line.clone());
        if lines.len() > KEEP {
            lines.drain(..lines.len() - KEEP);
        }
    });
    if persist() {
        let _ = fs::create_dir_all(rdpguard_core::paths::logs());
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file()) {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// The journal, oldest first.
pub fn lines() -> Vec<String> {
    with(|lines| lines.clone())
}

/// The request's name (`cmd` tag), without its arguments.
pub fn cmd_name(req: &rdpguard_core::ipc::Request) -> String {
    serde_json::to_value(req)
        .ok()
        .and_then(|v| v.get("cmd").and_then(|c| c.as_str()).map(str::to_string))
        .unwrap_or_else(|| "request".into())
}
