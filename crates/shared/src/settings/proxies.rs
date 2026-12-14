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

/// An id no entry of `list` has: one above the largest.
pub fn next_proxy_id(list: &[ProxyEntry]) -> u64 {
    list.iter().map(|p| p.id).max().unwrap_or(0) + 1
}

/// Gives every entry a distinct non-zero id; an entry with none (0) or with one an
/// earlier entry already has gets the next free one. Ids already distinct stay.
pub(super) fn assign_proxy_ids(list: &mut [ProxyEntry]) {
    let mut seen: Vec<u64> = Vec::with_capacity(list.len());
    let mut needs_id = Vec::new();
    for (index, proxy) in list.iter().enumerate() {
        if proxy.id == 0 || seen.contains(&proxy.id) {
            needs_id.push(index);
        } else {
            seen.push(proxy.id);
        }
    }
    let mut next = next_proxy_id(list);
    for index in needs_id {
        list[index].id = next;
        next += 1;
    }
}

/// Applies `change` to the entry with `id`, wherever it is now; nothing when it is gone.
/// Returns whether an entry was changed.
pub fn edit_proxy(list: &mut [ProxyEntry], id: u64, change: impl FnOnce(&mut ProxyEntry)) -> bool {
    match list.iter_mut().find(|p| p.id == id) {
        Some(proxy) => {
            change(proxy);
            true
        }
        None => false,
    }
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
            id: 0,
            enabled: true,
            kind: ProxyKind::Http,
            host: host.into(),
            port,
            username: Some("u".into()),
        }
    }

    fn with_id(id: u64, host: &str) -> ProxyEntry {
        ProxyEntry {
            id,
            ..entry(host, 1)
        }
    }

    fn ids(list: &[ProxyEntry]) -> Vec<u64> {
        list.iter().map(|p| p.id).collect()
    }

    #[test]
    fn every_entry_gets_a_distinct_non_zero_id() {
        let mut list = vec![
            with_id(0, "a"),
            with_id(5, "b"),
            with_id(5, "c"),
            with_id(0, "d"),
            with_id(2, "e"),
        ];
        assign_proxy_ids(&mut list);
        assert_eq!(
            ids(&list),
            [6, 5, 7, 8, 2],
            "kept where distinct, the rest above the largest"
        );
        let mut again = list.clone();
        assign_proxy_ids(&mut again);
        assert_eq!(again, list, "a repaired list stays as it is");
        assert_eq!(next_proxy_id(&list), 9);
        assert_eq!(next_proxy_id(&[]), 1);
    }

    #[test]
    fn an_edit_finds_its_entry_by_id_wherever_it_is() {
        let mut list = vec![with_id(1, "a"), with_id(2, "b"), with_id(3, "c")];
        // The edit was made when entry 2 was second; meanwhile it moved to the top.
        list.swap(0, 1);
        assert!(edit_proxy(&mut list, 2, |p| p.port = 3128));
        assert_eq!((list[0].host.as_str(), list[0].port), ("b", 3128));
        assert_eq!(
            list[1].port, 1,
            "the entry now at its old place is untouched"
        );
        // An entry that is gone is not replaced by another.
        list.retain(|p| p.id != 3);
        let before = list.clone();
        assert!(!edit_proxy(&mut list, 3, |p| p.port = 9));
        assert_eq!(list, before);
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
