//! Remote control of this computer: Windows' OpenSSH Server, reachable from the home network only.
//!
//! Two firewall rules carry the limit. The allow rule lets the home network in. The block rule covers
//! every other address, and Windows evaluates block rules first, so no other rule can widen it.

use crate::service::ServiceStatus;
use crate::{firewall, store};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoteAccessView {
    pub enabled: bool,
    pub installed: bool,
    pub running: bool,
    pub port: u16,
    /// Addresses that may connect (the local network range from Settings).
    pub range: String,
    pub computer: String,
    pub address: Option<String>,
    /// The server key's fingerprint, to compare on the first connection.
    pub fingerprint: Option<String>,
}

// Serializes turning on / off with the periodic rule check.
static LOCK: Mutex<()> = Mutex::new(());

fn data_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into())).join("ssh")
}

/// The ports in an sshd_config text. sshd listens on 22 when none is set.
fn parse_ports(config: &str) -> Vec<u16> {
    let ports: Vec<u16> = config
        .lines()
        .take_while(|l| !l.trim_start().to_ascii_lowercase().starts_with("match "))
        .filter_map(|l| {
            let mut w = l.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
            let (key, value) = (w.next()?, w.next()?);
            match key.to_ascii_lowercase().as_str() {
                "port" => value.parse().ok(),
                // "0.0.0.0:2222" / "[::]:2222"; an address without a port adds none.
                "listenaddress" if value.contains("]:") || value.matches(':').count() == 1 => value.rsplit(':').next()?.parse().ok(),
                _ => None,
            }
        })
        .collect();
    if ports.is_empty() { vec![22] } else { ports }
}

fn ports() -> Vec<u16> {
    parse_ports(&std::fs::read_to_string(data_dir().join("sshd_config")).unwrap_or_default())
}

/// First and last address of the home network. Only a private network qualifies: a range that
/// reaches public addresses would expose SSH to the internet.
pub fn home_bounds(range: &str) -> Result<(Ipv4Addr, Ipv4Addr)> {
    let r = range.trim();
    let bounds: Option<(Ipv4Addr, Ipv4Addr)> = if let Some((a, b)) = r.split_once('-') {
        a.parse().ok().zip(b.parse().ok())
    } else if let Some((ip, suffix)) = r.split_once('/') {
        let mask = match suffix.parse::<u32>() {
            Ok(p) if p <= 32 => Some(u32::MAX.checked_shl(32 - p).unwrap_or(0)),
            Ok(_) => None,
            Err(_) => suffix.parse::<Ipv4Addr>().ok().map(u32::from).filter(|m| m.leading_ones() + m.trailing_zeros() == 32),
        };
        ip.parse::<Ipv4Addr>().ok().zip(mask).map(|(ip, m)| {
            let first = u32::from(ip) & m;
            (Ipv4Addr::from(first), Ipv4Addr::from(first | !m))
        })
    } else {
        r.parse().ok().map(|ip: Ipv4Addr| (ip, ip))
    };
    // Which private block an address is in; both ends must be in the same one.
    let block = |ip: Ipv4Addr| match ip.octets() {
        [10, ..] => 1,
        [172, 16..=31, ..] => 2,
        [192, 168, ..] => 3,
        _ => 0,
    };
    match bounds {
        Some((a, b)) if a <= b && block(a) != 0 && block(a) == block(b) => Ok((a, b)),
        _ => bail!("Remote management needs a private local network range on the Open access page (e.g. 192.168.0.0-192.168.255.255), not '{r}'."),
    }
}

/// RemoteAddresses of the allow rule and of the block rule. IPv6 link-local addresses never leave the
/// home network, and Windows prefers them when connecting by computer name.
fn rule_addresses((first, last): (Ipv4Addr, Ipv4Addr)) -> (String, String) {
    let (before, after) = (Ipv4Addr::from(u32::from(first) - 1), Ipv4Addr::from(u32::from(last) + 1));
    (
        format!("{first}-{last},fe80::/10"),
        format!(
            "0.0.0.0-{before},{after}-255.255.255.255,\
             ::-fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff,fec0::-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"
        ),
    )
}

fn write_rules() -> Result<()> {
    let (allow, block) = rule_addresses(home_bounds(&store::local_range())?);
    let ports = ports().iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    firewall::set_ssh_rules(Some((&ports, &allow, &block)))
}

/// Keep the rules in place while remote control is on. Called periodically and after a change of the
/// local range; writes only when something differs. Never waits: `set` can hold the lock for minutes
/// while Windows downloads sshd, and the caller is the loop that also closes access windows.
pub fn sync() -> Result<()> {
    let _g = match LOCK.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
    };
    if store::remote_access() {
        write_rules().context("limiting SSH to the home network")?;
    }
    Ok(())
}

fn powershell(script: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let script = format!("$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; {script}");
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .context("starting PowerShell")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.lines().next().unwrap_or("PowerShell failed").trim());
    }
    Ok(())
}

/// Turn remote control on or off. The first time, Windows downloads its OpenSSH Server component,
/// which can take a few minutes.
pub fn set(on: bool) -> Result<RemoteAccessView> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if on {
        // Rules first, so SSH is never reachable from outside, not even while it starts.
        write_rules()?;
        // Automatic only once it runs: after a failed start the rules are removed below, and sshd must
        // not come up without them at the next boot.
        let started = powershell(
            "if (-not (Get-Service sshd -ErrorAction SilentlyContinue)) { \
               Add-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0' | Out-Null }; \
             Set-Service sshd -StartupType Manual; Start-Service sshd; \
             Set-Service sshd -StartupType Automatic",
        )
        .context("turning on the Windows OpenSSH Server");
        if let Err(e) = started.and_then(|()| store::set_remote_access(true)) {
            if !store::remote_access() && crate::service::state_of("sshd") != ServiceStatus::Running {
                // Nothing listens, so there is nothing to limit.
                let _ = firewall::set_ssh_rules(None);
            }
            return Err(e);
        }
        crate::info!("Remote management over SSH is on for {}", store::local_range());
    } else {
        // Stop first: without the rules a running sshd could be open to everyone.
        powershell(
            "if (Get-Service sshd -ErrorAction SilentlyContinue) { \
               Set-Service sshd -StartupType Manual; Stop-Service sshd -Force }",
        )
        .context("turning off the Windows OpenSSH Server")?;
        store::set_remote_access(false)?;
        firewall::set_ssh_rules(None)?;
        crate::info!("Remote management over SSH is off");
    }
    Ok(view())
}

pub fn view() -> RemoteAccessView {
    let state = crate::service::state_of("sshd");
    let key = std::fs::read_to_string(data_dir().join("ssh_host_ed25519_key.pub")).ok();
    // The address this computer uses towards other networks; connecting a UDP socket sends nothing.
    let address = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .ok()
        .map(|a| a.ip().to_string());
    RemoteAccessView {
        enabled: store::remote_access(),
        installed: state != ServiceStatus::NotInstalled,
        running: state == ServiceStatus::Running,
        port: ports()[0],
        range: store::local_range(),
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
        address,
        fingerprint: key.and_then(|k| crate::remote::fingerprint(&k).ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_ranges() {
        let b = |r| home_bounds(r).ok().map(|(a, b)| format!("{a} {b}"));
        assert_eq!(b("192.168.0.0-192.168.255.255").as_deref(), Some("192.168.0.0 192.168.255.255"));
        assert_eq!(b("10.1.2.3/8").as_deref(), Some("10.0.0.0 10.255.255.255"));
        assert_eq!(b("192.168.1.7/255.255.255.0").as_deref(), Some("192.168.1.0 192.168.1.255"));
        assert_eq!(b("192.168.1.7").as_deref(), Some("192.168.1.7 192.168.1.7"));
        for bad in ["0.0.0.0/0", "8.8.8.8", "10.0.0.0-192.168.1.1", "192.168.2.0-192.168.1.0", "192.168.0.0/8", "192.168.1.1/255.0.255.0", ""] {
            assert_eq!(b(bad), None, "{bad}");
        }
    }

    #[test]
    fn block_rule_covers_everything_else() {
        let (allow, block) = rule_addresses(home_bounds("192.168.1.0/24").unwrap());
        assert!(allow.starts_with("192.168.1.0-192.168.1.255,"));
        assert!(block.starts_with("0.0.0.0-192.168.0.255,192.168.2.0-255.255.255.255,"));
        firewall::check_addresses(&allow).unwrap();
        firewall::check_addresses(&block).unwrap();
    }

    #[test]
    fn sync_does_not_wait_for_an_install() {
        let _busy = LOCK.lock().unwrap();
        std::thread::spawn(|| sync().unwrap()).join().unwrap();
    }

    #[test]
    fn reads_ports() {
        assert_eq!(parse_ports(""), [22]);
        assert_eq!(parse_ports("#Port 22\nPort 2222\n  port=2200\nMatch User x\nPort 9"), [2222, 2200]);
        assert_eq!(parse_ports("ListenAddress 0.0.0.0:2022\nListenAddress ::\n"), [2022]);
    }
}
