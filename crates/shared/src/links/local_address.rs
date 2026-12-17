//! Whether a host names this machine or a network that is not the public internet.
//!
//! Decided on the text of the host only: a name that resolves to such an address (a
//! router's name, or a public name pointed at 127.0.0.1) is not caught. Looking names
//! up would cost a lookup per link and could still be answered differently when the
//! page is fetched; the deep scan takes that as a known limit.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The special-use name for this machine (RFC 6761); its subdomains are this machine too.
const LOCALHOST: &str = "localhost";

/// Whether `host` (as a URL writes it: a name, an IPv4 address, or an IPv6 address in
/// brackets) is this machine, a private, link-local or shared network, or an address
/// that is no single public host (unspecified, broadcast, multicast, reserved).
pub fn is_local_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == LOCALHOST || host.ends_with(&format!(".{LOCALHOST}")) {
        return true;
    }
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&host);
    match bare.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => local_v4(a),
        Ok(IpAddr::V6(a)) => local_v6(a),
        Err(_) => false,
    }
}

/// First octet of "this network" (0.0.0.0/8) and of the reserved block (240.0.0.0/4).
const THIS_NETWORK: u8 = 0;
const RESERVED_FROM: u8 = 240;
/// The shared address space of carrier-grade NAT: 100.64.0.0/10.
const SHARED_FIRST: u8 = 100;
const SHARED_MASK: u8 = 0b1100_0000;
const SHARED_SECOND: u8 = 64;

fn local_v4(a: Ipv4Addr) -> bool {
    let [first, second, ..] = a.octets();
    a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_multicast()
        || first == THIS_NETWORK
        || first >= RESERVED_FROM
        || (first == SHARED_FIRST && second & SHARED_MASK == SHARED_SECOND)
}

/// Unique local addresses (fc00::/7) and link-local unicast (fe80::/10), by their first
/// sixteen bits.
const UNIQUE_LOCAL_MASK: u16 = 0xfe00;
const UNIQUE_LOCAL: u16 = 0xfc00;
const LINK_LOCAL_MASK: u16 = 0xffc0;
const LINK_LOCAL: u16 = 0xfe80;

fn local_v6(a: Ipv6Addr) -> bool {
    // An IPv4 address written as IPv6 (::ffff:a.b.c.d) reaches that IPv4 address.
    if let Some(v4) = a.to_ipv4_mapped() {
        return local_v4(v4);
    }
    let first = a.segments()[0];
    a.is_loopback()
        || a.is_unspecified()
        || a.is_multicast()
        || first & UNIQUE_LOCAL_MASK == UNIQUE_LOCAL
        || first & LINK_LOCAL_MASK == LINK_LOCAL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_private_and_link_local_ipv4_are_local() {
        for host in [
            "127.0.0.1", "127.255.0.9", "10.0.0.1", "10.255.255.255", "172.16.0.1", "172.31.255.254",
            "192.168.0.1", "192.168.255.1", "169.254.10.20", "0.0.0.0", "0.1.2.3", "100.64.0.1",
            "255.255.255.255", "224.0.0.1",
        ] {
            assert!(is_local_host(host), "{host}");
        }
    }

    #[test]
    fn local_ipv6_and_names_are_local() {
        for host in [
            "[::1]", "::1", "[::]", "[fc00::1]", "[fd12:3456::1]", "[fe80::1]", "[febf::1]",
            "[::ffff:127.0.0.1]", "[::ffff:192.168.1.1]", "[::ffff:7f00:1]", "localhost", "LOCALHOST.",
            "LocalHost", "printer.localhost", "[ff02::1]",
        ] {
            assert!(is_local_host(host), "{host}");
        }
    }

    #[test]
    fn public_addresses_and_names_are_not_local() {
        for host in [
            "93.184.216.34", "8.8.8.8", "172.15.255.255", "172.32.0.1", "192.167.1.1", "169.255.0.1",
            "100.63.255.255", "100.128.0.1", "11.0.0.1", "[2001:db8::1]", "[2606:4700::1111]",
            "[::ffff:8.8.8.8]", "[fbff::1]", "[fec0::1]", "example.com", "localhost.example.com",
            "mylocalhost", "10.example.com",
        ] {
            assert!(!is_local_host(host), "{host}");
        }
    }
}
