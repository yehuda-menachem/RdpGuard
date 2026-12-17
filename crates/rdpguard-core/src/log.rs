//! Tiny rolling file logger: "yyyy-MM-dd HH:mm:ss.fff [LEVEL] message", 10 MB per file, newest 30 kept.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_FILES: usize = 30;

static CURRENT: Mutex<Option<PathBuf>> = Mutex::new(None);

fn new_file() -> PathBuf {
    let dir = crate::paths::logs();
    let _ = fs::create_dir_all(&dir);
    let name = format!(
        "log_{}_p{}.txt",
        chrono::Local::now().format("%Y%m%d_%H%M%S"),
        std::process::id()
    );
    prune(&dir);
    dir.join(name)
}

fn prune(dir: &std::path::Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("log_"))
        .collect();
    if files.len() < MAX_FILES {
        return;
    }
    // Names embed the timestamp, so lexical order is chronological.
    files.sort_by_key(|e| e.file_name());
    for f in &files[..files.len() + 1 - MAX_FILES] {
        let _ = fs::remove_file(f.path());
    }
}

pub fn write(level: &str, msg: &str) {
    let line = format!("{} [{level}] {msg}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"));
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let path = cur.get_or_insert_with(new_file);
    if fs::metadata(&*path).is_ok_and(|m| m.len() >= MAX_FILE_BYTES) {
        *path = new_file();
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&*path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Last `n` lines across the newest log files.
pub fn tail(n: usize) -> Vec<String> {
    let Ok(rd) = fs::read_dir(crate::paths::logs()) else { return vec![] };
    // Only our rolling files: the UI keeps its own `ui-errors.log` in the same folder.
    let mut files: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("log_"))
        .map(|e| e.path())
        .collect();
    files.sort();
    let mut out: Vec<String> = Vec::new();
    for f in files.iter().rev() {
        let Ok(text) = fs::read_to_string(f) else { continue };
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        lines.append(&mut out);
        out = lines;
        if out.len() >= n {
            break;
        }
    }
    let skip = out.len().saturating_sub(n);
    out.split_off(skip)
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log::write("INFO", &format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log::write("WARN", &format!($($t)*)) } }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::log::write("ERROR", &format!($($t)*)) } }
