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

/// The largest proxy id: ids pass through JavaScript in the front end, whose numbers
/// hold whole numbers exactly only up to 2^53 - 1.
pub const MAX_PROXY_ID: u64 = (1 << 53) - 1;

/// An id that may be kept: 1 to `MAX_PROXY_ID`.
fn usable_id(id: u64) -> bool {
    (1..=MAX_PROXY_ID).contains(&id)
}

/// A new id no entry of `lists` has and above `seen` (the largest id ever handed out
/// or seen, so an id is not reused while an old entry may still come back). When no id
/// is left above, the smallest one no list uses.
pub fn next_proxy_id(lists: &[&[ProxyEntry]], seen: u64) -> u64 {
    let used = || lists.iter().flat_map(|list| list.iter().map(|p| p.id));
    let highest = used()
        .filter(|id| usable_id(*id))
        .chain([seen.min(MAX_PROXY_ID)])
        .max();
    match highest.unwrap_or(0).checked_add(1) {
        Some(next) if usable_id(next) => next,
        // Nothing left above: the smallest id no list uses (there are far fewer entries
        // than ids, so one is always found).
        _ => (1..=MAX_PROXY_ID)
            .find(|id| used().all(|u| u != *id))
            .unwrap_or(MAX_PROXY_ID),
    }
}

/// Gives every entry a distinct id between 1 and `MAX_PROXY_ID`; an entry with none,
/// with one out of range or with one an earlier entry already has gets a new one.
/// Ids already fine stay. Never panics, whatever the ids are.
pub(super) fn assign_proxy_ids(list: &mut [ProxyEntry]) {
    let mut seen: Vec<u64> = Vec::with_capacity(list.len());
    let mut needs_id = Vec::new();
    for (index, proxy) in list.iter().enumerate() {
        if !usable_id(proxy.id) || seen.contains(&proxy.id) {
            needs_id.push(index);
        } else {
            seen.push(proxy.id);
        }
    }
    // Those to replace must not count as taken, so they are cleared first.
    for &index in &needs_id {
        list[index].id = 0;
    }
    for index in needs_id {
        let id = next_proxy_id(&[list], 0);
        list[index].id = id;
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
        assert_eq!(next_proxy_id(&[&list], 0), 9);
        assert_eq!(next_proxy_id(&[], 0), 1);
    }

    #[test]
    fn ids_out_of_range_are_replaced_without_panicking() {
        let mut list = vec![
            with_id(u64::MAX, "a"),
            with_id(MAX_PROXY_ID, "b"),
            with_id(MAX_PROXY_ID + 1, "c"),
            with_id(0, "d"),
        ];
        assign_proxy_ids(&mut list);
        let got = ids(&list);
        assert_eq!(got[1], MAX_PROXY_ID, "the largest usable id stays");
        assert!(
            got.iter().all(|id| (1..=MAX_PROXY_ID).contains(id)),
            "{got:?}"
        );
        let mut distinct = got.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), got.len(), "{got:?}");
        // With the largest id taken, the next one is the smallest free one.
        assert_eq!(
            next_proxy_id(&[&[with_id(MAX_PROXY_ID, "x"), with_id(1, "y")]], 0),
            2
        );
        assert_eq!(
            next_proxy_id(&[], u64::MAX),
            1,
            "a broken mark cannot overflow"
        );
    }

    #[test]
    fn an_id_is_not_reused_while_its_entry_may_come_back() {
        // Entry 3 was removed locally, but the removal is not confirmed yet.
        let confirmed = vec![with_id(1, "a"), with_id(2, "b"), with_id(3, "c")];
        let local = vec![with_id(1, "a"), with_id(2, "b")];
        let new_id = next_proxy_id(&[&local, &confirmed], 3);
        assert_eq!(new_id, 4);
        // Even when every list has forgotten 3, the page's mark still has it.
        assert_eq!(next_proxy_id(&[&local], 3), 4);
        // The removal is dropped: entry 3 is back. The add and its host edit, applied on
        // that list, touch only the new entry.
        let mut back = confirmed.clone();
        back.push(ProxyEntry {
            id: new_id,
            ..entry("", 8080)
        });
        assert!(edit_proxy(&mut back, new_id, |p| p.host = "new.example".into()));
        assert_eq!(back[2], with_id(3, "c"), "the restored entry is untouched");
        assert_eq!(back[3].host, "new.example");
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
