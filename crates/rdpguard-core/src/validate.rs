//! The single definition of "an address this tool will put into a firewall rule".
//! Addresses arrive from the pipe / Telegram (untrusted) and are concatenated into a rule's
//! RemoteAddresses, so anything with ',', '*', spaces or ranges would inject extra scope.

use std::net::Ipv4Addr;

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

/// Private/loopback/link-local addresses: never banned by brute-force protection.
pub fn is_local_ip(s: &str) -> bool {
    s.trim()
        .parse::<Ipv4Addr>()
        .is_ok_and(|ip| ip.is_private() || ip.is_loopback() || ip.is_link_local())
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
    }
}
