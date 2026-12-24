//! Ready-made `.rdp` connection files. They never hold a password: Windows can only read a stored
//! one back under the account and computer that wrote it.

use anyhow::{bail, Result};

/// `host`, or `host:port` when the port is not the default. A port already typed after the address
/// (a router that forwards another one) is kept.
fn full_address(address: &str, port: u16) -> Result<String> {
    let a = address.trim();
    let ok = |c: char| c.is_alphanumeric() || "-._:[]%".contains(c);
    if a.is_empty() || a.len() > 255 || !a.chars().all(ok) {
        bail!("'{a}' is not a valid address or computer name.");
    }
    let (host, typed) = if a.parse::<std::net::Ipv6Addr>().is_ok() {
        (format!("[{a}]"), None)
    } else if let Some((h, p)) = a.rsplit_once(':').filter(|_| !a.ends_with(']')) {
        match p.parse::<u16>() {
            Ok(p) if p != 0 && !h.is_empty() && (!h.contains(':') || h.ends_with(']')) => (h.to_string(), Some(p)),
            _ => bail!("'{a}' is not a valid address or computer name."),
        }
    } else {
        (a.to_string(), None)
    };
    Ok(match typed.unwrap_or(port) {
        crate::DEFAULT_RDP_PORT => host,
        p => format!("{host}:{p}"),
    })
}

/// The bytes of the file, as mstsc itself writes them (UTF-16 with a BOM, so any user name works).
/// An empty `user` leaves the name to be asked for. Everything not listed keeps mstsc's defaults.
pub fn build(address: &str, port: u16, user: &str) -> Result<Vec<u8>> {
    let address = full_address(address, port)?;
    let user = user.trim();
    if user.len() > 256 || user.chars().any(char::is_control) {
        bail!("'{user}' is not a valid user name.");
    }
    let mut text = format!("full address:s:{address}\r\nauthentication level:i:2\r\nprompt for credentials:i:0\r\n");
    if !user.is_empty() {
        text += &format!("username:s:{user}\r\n");
    }
    Ok(std::iter::once(0xFEFFu16).chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect())
}

/// A file name for this user, without characters Windows refuses.
pub fn file_name(address: &str, user: &str) -> String {
    let user = user.trim().rsplit('\\').next().unwrap_or_default();
    let name = [address.trim(), user].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" - ");
    let name: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    format!("{name}.rdp")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let a = |s: &str, p| full_address(s, p).ok();
        assert_eq!(a(" srv.example.com ", 3389).as_deref(), Some("srv.example.com"));
        assert_eq!(a("203.0.113.7", 5000).as_deref(), Some("203.0.113.7:5000"));
        assert_eq!(a("203.0.113.7:6000", 5000).as_deref(), Some("203.0.113.7:6000"), "a typed port wins");
        assert_eq!(a("2001:db8::1", 3389).as_deref(), Some("[2001:db8::1]"));
        assert_eq!(a("[2001:db8::1]:6000", 3389).as_deref(), Some("[2001:db8::1]:6000"));
        for bad in ["", "a b", "srv:", "srv:0", "srv:99999", ":3389", "a:b:1", "srv\r\nusername:s:x"] {
            assert_eq!(a(bad, 3389), None, "{bad:?}");
        }
    }

    #[test]
    fn file_is_utf16_and_has_no_password() {
        let bytes = build("srv", 3389, r"PC\דנה").expect("built");
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        let units: Vec<u16> = bytes[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16(&units).expect("valid UTF-16");
        assert!(text.contains("username:s:PC\\דנה\r\n") && !text.contains("password"));
        assert!(build("srv", 3389, "a\r\nb").is_err(), "a line break would add settings");
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name("srv:5000", r"PC\dana"), "srv_5000 - dana.rdp");
        assert_eq!(file_name("srv", ""), "srv.rdp");
    }
}
