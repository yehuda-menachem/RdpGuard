//! RdpGuard: one executable, three roles.
//! - no arguments  -> desktop UI (Tauri)
//! - `relay`       -> server side of remote control, started over SSH
//! - `--service`   -> Windows service host (started by the SCM)
//! - anything else -> command-line interface

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod ui;

fn main() {
    // Started by ssh.exe to ask for the password (see `remote::connect`).
    if let Ok(password) = std::env::var(rdpguard_core::remote::ASKPASS_ENV) {
        println!("{password}");
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => ui::run(),
        Some(rdpguard_core::SERVICE_ARG) => std::process::exit(rdpguard_core::service::run()),
        // Speaks over its stdin/stdout pipes, so it must not attach to a console.
        Some(rdpguard_core::remote::RELAY_ARG) => {
            if let Err(e) = ui::relay() {
                eprintln!("error: {e:#}");
                std::process::exit(1);
            }
        }
        Some(_) => {
            attach_parent_console();
            std::process::exit(cli::run(&args));
        }
    }
}

/// A `windows_subsystem = "windows"` exe has no console; borrow the parent terminal's so CLI output
/// is visible. std re-reads the standard handles on every write, so attaching late is enough.
fn attach_parent_console() {
    #[cfg(windows)]
    {
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(process_id: u32) -> i32;
        }
        // SAFETY: AttachConsole takes a plain integer and has no memory-safety preconditions;
        // failure (no parent console, or already attached) is reported via the return value only.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
