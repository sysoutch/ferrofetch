//! Which stored proxy passwords a change of the proxy list leaves without an owner.
//! A proxy's password is kept in the credential store under its address; the engine
//! builds that key from `proxy_address`, and so do the settings pages when they decide
//! what to delete, so both always mean the same entry. The Windows credential store
//! compares names without letter case, so the address is lower case here too.

use std::fmt;

use super::ProxyEntry;

/// A proxy's address as its stored password is named: the host without surrounding
/// blanks, in lower case, and the port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyAddress {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for ProxyAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

/// The address a proxy's password is stored under; `None` for an entry without a host,
/// which cannot have a stored password.
pub fn proxy_address(host: &str, port: u16) -> Option<ProxyAddress> {
    let host = host.trim();
    (!host.is_empty()).then(|| ProxyAddress {
        host: host.to_lowercase(),
        port,
    })
}

/// The addresses used by some entry of `before` and by none of `after`: their stored
/// passwords are no longer used and are to be deleted. In the order of `before`, each
/// once.
pub fn stale_proxy_passwords(before: &[ProxyEntry], after: &[ProxyEntry]) -> Vec<ProxyAddress> {
    let address = |p: &ProxyEntry| proxy_address(&p.host, p.port);
    let still_used: Vec<ProxyAddress> = after.iter().filter_map(address).collect();
    let mut stale: Vec<ProxyAddress> = Vec::new();
    for gone in before.iter().filter_map(address) {
        if !still_used.contains(&gone) && !stale.contains(&gone) {
            stale.push(gone);
        }
    }
    stale
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProxyKind;

    fn stale(before: &[ProxyEntry], after: &[ProxyEntry]) -> Vec<String> {
        stale_proxy_passwords(before, after)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn entry(host: &str, port: u16) -> ProxyEntry {
        ProxyEntry {
            enabled: true,
            kind: ProxyKind::Http,
            host: host.into(),
            port,
            username: Some("u".into()),
        }
    }

    #[test]
    fn the_address_ignores_case_and_blanks() {
        assert_eq!(
            proxy_address(" Proxy.Example ", 8080).map(|a| a.to_string()),
            Some("proxy.example:8080".to_string())
        );
        assert_eq!(proxy_address("   ", 8080), None);
    }

    #[test]
    fn removing_one_of_two_entries_with_one_address_deletes_nothing() {
        let before = vec![entry("p.example", 1), entry("P.example ", 1)];
        let after = vec![entry("P.example ", 1)];
        assert!(stale(&before, &after).is_empty());
    }

    #[test]
    fn removing_the_only_entry_deletes_its_password() {
        let before = vec![entry("p.example", 1), entry("q.example", 2)];
        let after = vec![entry("q.example", 2)];
        assert_eq!(stale(&before, &after), ["p.example:1"]);
    }

    #[test]
    fn an_address_edit_deletes_the_old_password_unless_it_is_shared() {
        let before = vec![entry("p.example", 1), entry("q.example", 2)];
        let port_edited = vec![entry("p.example", 3), entry("q.example", 2)];
        assert_eq!(stale(&before, &port_edited), ["p.example:1"]);
        let host_edited = vec![entry("r.example", 1), entry("q.example", 2)];
        assert_eq!(stale(&before, &host_edited), ["p.example:1"]);

        let shared = vec![entry("p.example", 1), entry("p.example", 1)];
        let one_edited = vec![entry("p.example", 9), entry("p.example", 1)];
        assert!(stale(&shared, &one_edited).is_empty());
    }

    #[test]
    fn swapping_two_addresses_deletes_nothing() {
        let before = vec![entry("p.example", 1), entry("q.example", 2)];
        let after = vec![entry("q.example", 2), entry("p.example", 1)];
        assert!(stale(&before, &after).is_empty());
        let readdressed = vec![entry("q.example", 2), entry("P.EXAMPLE", 1)];
        assert!(stale(&before, &readdressed).is_empty());
    }

    #[test]
    fn a_case_or_blank_change_is_the_same_address() {
        let before = vec![entry("p.example", 1)];
        let after = vec![entry("  P.Example", 1)];
        assert!(stale(&before, &after).is_empty());
    }

    #[test]
    fn entries_without_a_host_have_nothing_stored() {
        let before = vec![entry("", 8080), entry("p.example", 1)];
        assert_eq!(stale(&before, &[]), ["p.example:1"]);
        let twice = vec![entry("p.example", 1), entry("p.example", 1)];
        assert_eq!(stale(&twice, &[]), ["p.example:1"], "each once");
    }
}
