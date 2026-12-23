//! The single definition of "an address this tool will put into a firewall rule".
//! Addresses arrive from the pipe / Telegram (untrusted) and are concatenated into a rule's
//! RemoteAddresses, so anything with ',', '*', spaces or ranges would inject extra scope.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

/// Plain dotted-quad IPv4 only (rejects shorthand like "10", ranges, CIDR, IPv6).
pub fn is_valid_ipv4(s: &str) -> bool {
    let s = s.trim();
    s.parse::<Ipv4Addr>().is_ok() && s.matches('.').count() == 3
}

/// "ip-ip", "ip/prefix", "ip/mask" or a single IPv4. Nothing with ',', ' ' or '*'.
pub fn is_valid_local_range(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.contains([',', ' ', '*']) {
        return false;
    }
    if let Some((a, b)) = s.split_once('-') {
        return is_valid_ipv4(a) && is_valid_ipv4(b);
    }
    if let Some((ip, suffix)) = s.split_once('/') {
        return is_valid_ipv4(ip)
            && match suffix.parse::<u8>() {
                Ok(p) => p <= 32,
                Err(_) => is_valid_ipv4(suffix),
            };
    }
    is_valid_ipv4(s)
}

/// What a ban on `s` covers, in canonical form: an IPv4 address as itself, an IPv6 address as its
/// /64 network (one host can use any address in its /64, so a single-address ban is worthless).
/// None when `s` is not an address.
pub fn ban_target(s: &str) -> Option<String> {
    let s = s.trim();
    let addr = s.strip_suffix("/64").filter(|a| a.contains(':')).unwrap_or(s);
    match addr.split('%').next()?.parse().ok()? {
        IpAddr::V4(ip) => Some(ip.to_string()),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => Some(v4.to_string()),
            None => Some(format!("{}/64", net64(ip))),
        },
    }
}

fn net64(ip: Ipv6Addr) -> Ipv6Addr {
    Ipv6Addr::from(u128::from(ip) >> 64 << 64)
}

/// Private/loopback/link-local addresses and this machine's own IPv6 network: never banned by
/// brute-force protection. Takes an address or a `ban_target`.
pub fn is_local_ip(s: &str) -> bool {
    match s.trim().trim_end_matches("/64").parse() {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            // The ::/64 network holds loopback and the unspecified address.
            net64(ip).is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local() || is_on_link(ip)
        }
        Err(_) => false,
    }
}

/// True when this machine has an address in the same /64: LAN hosts use public IPv6 addresses, and
/// banning their /64 would cut off the whole LAN. Asks the routing table for the source address it
/// would use; connecting a UDP socket sends nothing.
fn is_on_link(ip: Ipv6Addr) -> bool {
    let source = UdpSocket::bind("[::]:0").and_then(|s| {
        s.connect((ip, 9))?;
        s.local_addr()
    });
    matches!(source.map(|a| a.ip()), Ok(IpAddr::V6(src)) if net64(src) == net64(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4() {
        assert!(is_valid_ipv4("1.2.3.4"));
        assert!(is_valid_ipv4(" 10.0.0.1 "));
        for bad in ["10", "1.2.3", "1.2.3.4/32", "1.2.3.4,5.6.7.8", "*", "", "::1", "1.2.3.256"] {
            assert!(!is_valid_ipv4(bad), "{bad}");
        }
    }

    #[test]
    fn local_range() {
        for ok in ["192.168.0.0-192.168.255.255", "10.0.0.0/8", "10.0.0.0/255.0.0.0", "10.1.1.1"] {
            assert!(is_valid_local_range(ok), "{ok}");
        }
        for bad in ["*", "10.0.0.0/33", "1.1.1.1,2.2.2.2", "1.1.1.1 - 2.2.2.2", "", "10.0.0.0/x"] {
            assert!(!is_valid_local_range(bad), "{bad}");
        }
    }

    #[test]
    fn local_ip() {
        assert!(is_local_ip("192.168.1.5"));
        assert!(is_local_ip("127.0.0.1"));
        assert!(!is_local_ip("8.8.8.8"));
        for local in ["::1", "::/64", "fe80::1", "fe80::/64", "fd12:3456::1"] {
            assert!(is_local_ip(local), "{local}");
        }
        assert!(!is_local_ip("2001:db8:1:2::/64"));
    }

    #[test]
    fn ban_targets() {
        assert_eq!(ban_target(" 203.0.113.7 ").as_deref(), Some("203.0.113.7"));
        assert_eq!(ban_target("::ffff:198.51.100.7").as_deref(), Some("198.51.100.7"));
        for same in ["2001:db8:1:2:3:4:5:6", "2001:DB8:1:2::/64", "2001:db8:1:2::9%4"] {
            assert_eq!(ban_target(same).as_deref(), Some("2001:db8:1:2::/64"), "{same}");
        }
        for bad in ["", "-", "*", "10.0.0", "1.2.3.4/24", "1.2.3.4/64", "2001:db8::/32", "::/0", "1.1.1.1,2.2.2.2"] {
            assert_eq!(ban_target(bad), None, "{bad}");
        }
    }
}
