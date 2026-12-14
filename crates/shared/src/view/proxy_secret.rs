//! When the Connections page may store or remove a proxy's password. The engine deletes
//! the stored passwords that a settings change leaves unused when it applies that change,
//! so a password sent while a change is still on its way could be deleted by it, or be
//! stored for an address the change never makes. So the page sends only against settings
//! the engine has confirmed: it waits until nothing is pending, then sends only if the
//! confirmed list holds the row's entry at the address the row showed.

use crate::{proxy_address, ProxyAddress, ProxyEntry};

/// What to do with a password the user asked to store or remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretGate {
    /// Settings changes are still pending or on their way: decide once they are settled.
    Wait,
    /// The confirmed settings hold the entry at that address: send it now.
    Send,
    /// The entry is not in the confirmed settings (its addition was dropped, or it was
    /// removed): send nothing.
    EntryGone,
    /// The confirmed entry has another address than the one shown (the address edit was
    /// dropped, or changed again): send nothing.
    AddressChanged,
}

/// `settled`: no settings edit is pending or in flight. `confirmed`: the proxies of the
/// settings the engine last reported. `id` and `shown`: the row's entry and the address
/// it showed when the button was pressed.
pub fn proxy_secret_gate(
    settled: bool,
    confirmed: &[ProxyEntry],
    id: u64,
    shown: &ProxyAddress,
) -> SecretGate {
    if !settled {
        return SecretGate::Wait;
    }
    match confirmed.iter().find(|p| p.id == id) {
        None => SecretGate::EntryGone,
        Some(p) if proxy_address(&p.host, p.port).as_ref() == Some(shown) => SecretGate::Send,
        Some(_) => SecretGate::AddressChanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProxyKind;

    fn entry(id: u64, host: &str, port: u16) -> ProxyEntry {
        ProxyEntry {
            id,
            enabled: true,
            kind: ProxyKind::Http,
            host: host.into(),
            port,
            username: Some("u".into()),
        }
    }

    fn address(host: &str, port: u16) -> ProxyAddress {
        proxy_address(host, port).unwrap()
    }

    #[test]
    fn nothing_is_sent_while_changes_are_pending() {
        let confirmed = vec![entry(1, "a.example", 1)];
        assert_eq!(
            proxy_secret_gate(false, &confirmed, 1, &address("a.example", 1)),
            SecretGate::Wait
        );
    }

    #[test]
    fn a_confirmed_entry_at_the_shown_address_is_sent() {
        let confirmed = vec![entry(1, "A.Example ", 1)];
        assert_eq!(
            proxy_secret_gate(true, &confirmed, 1, &address("a.example", 1)),
            SecretGate::Send,
            "the address compares as the credential store does"
        );
    }

    #[test]
    fn a_dropped_change_sends_nothing() {
        // The addition was dropped: the entry never reached the engine.
        assert_eq!(
            proxy_secret_gate(true, &[], 7, &address("a.example", 1)),
            SecretGate::EntryGone
        );
        // The address edit was dropped: the engine still has the old address.
        let confirmed = vec![entry(1, "a.example", 1)];
        assert_eq!(
            proxy_secret_gate(true, &confirmed, 1, &address("a.example", 2)),
            SecretGate::AddressChanged
        );
    }

    #[test]
    fn a_re_added_address_is_sent_only_after_the_removal_is_confirmed() {
        // Entry 1 at A is being removed and entry 2 at A added; Save pressed on entry 2.
        let shown = address("a.example", 1);
        let before = vec![entry(1, "a.example", 1)];
        assert_eq!(
            proxy_secret_gate(false, &before, 2, &shown),
            SecretGate::Wait
        );
        // Both confirmed: the removal has already deleted A's old password, so storing
        // now is safe.
        let after = vec![entry(2, "a.example", 1)];
        assert_eq!(proxy_secret_gate(true, &after, 2, &shown), SecretGate::Send);
    }
}
