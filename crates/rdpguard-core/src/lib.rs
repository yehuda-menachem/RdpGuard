//! RdpGuard core: everything except the UI. Time-windowed RDP access control through the
//! Windows Firewall, plus brute-force banning, session monitoring and a Telegram bot.

pub mod bruteforce;
pub mod firewall;
pub mod history;
pub mod ipc;
pub mod log;
pub mod model;
pub mod paths;
pub mod accounts;
pub mod rdpconfig;
pub mod rdpextras;
pub mod rdpfile;
pub mod reg;
pub mod remote;
pub mod service;
pub mod sessions;
pub mod sshd;
pub mod store;
pub mod telegram;
pub mod validate;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SERVICE_NAME: &str = "RdpGuardService";
pub const SERVICE_DISPLAY_NAME: &str = "RdpGuard Service";
pub const SERVICE_ARG: &str = "--service";
pub const DEFAULT_RDP_PORT: u16 = 3389;
pub const DEFAULT_LOCAL_RANGE: &str = "192.168.0.0-192.168.255.255";
