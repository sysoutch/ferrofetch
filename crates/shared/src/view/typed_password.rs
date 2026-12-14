//! Which address a password typed into a proxy row belongs to, and when it is given up.
//! A password is typed for the address the row shows at that moment. Only the user's own
//! host or port commit in that row takes it along to a new address (type a password, then
//! correct the host, then Save: it is meant for the corrected host). Any other change of
//! the shown address (a dropped save putting the old address back, a report from the
//! engine) leaves a password typed for an address the row no longer shows: it is emptied,
//! so a later Save cannot store it under an address it was never meant for.

use crate::ProxyAddress;

/// The address a row shows; `None` while it has no host.
pub type RowAddress = Option<ProxyAddress>;

/// What becomes of the typed password when the row's shown address is looked at again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypedPassword {
    /// No password is typed: nothing to do.
    NoneTyped,
    /// It stays in the field and belongs to this address from now on.
    Kept { belongs_to: RowAddress },
    /// The row shows another address than the one it was typed for: empty the field and
    /// say that it must be typed again.
    Emptied,
}

/// `belongs_to`: the address the typed password was typed for (`None`: nothing typed).
/// `shown`: the address the row shows now, or will show once its own commit is applied.
/// `own_commit`: the change to `shown` is this row's host or port commit by the user.
/// Addresses compare as `proxy_address` builds them, so a host that differs only in
/// letter case or surrounding blanks is the same address.
pub fn typed_password_after(
    belongs_to: Option<&RowAddress>,
    shown: &RowAddress,
    own_commit: bool,
) -> TypedPassword {
    match belongs_to {
        None => TypedPassword::NoneTyped,
        Some(typed_for) if typed_for == shown || own_commit => TypedPassword::Kept {
            belongs_to: shown.clone(),
        },
        Some(_) => TypedPassword::Emptied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy_address;

    fn kept(host: &str, port: u16) -> TypedPassword {
        TypedPassword::Kept {
            belongs_to: proxy_address(host, port),
        }
    }

    #[test]
    fn the_rows_own_host_commit_takes_the_password_along() {
        let typed_for = proxy_address("a.example", 8080);
        let shown = proxy_address("b.example", 8080);
        assert_eq!(
            typed_password_after(Some(&typed_for), &shown, true),
            kept("b.example", 8080)
        );
    }

    #[test]
    fn the_rows_own_port_commit_takes_the_password_along() {
        let typed_for = proxy_address("a.example", 8080);
        let shown = proxy_address("a.example", 3128);
        assert_eq!(
            typed_password_after(Some(&typed_for), &shown, true),
            kept("a.example", 3128)
        );
    }

    #[test]
    fn a_password_typed_before_the_host_follows_the_host_commit() {
        // A new row: the password was typed while the row had no host yet.
        let typed_for: RowAddress = None;
        let shown = proxy_address("a.example", 8080);
        assert_eq!(
            typed_password_after(Some(&typed_for), &shown, true),
            kept("a.example", 8080)
        );
    }

    #[test]
    fn a_revert_after_a_dropped_save_empties_it() {
        // Host B was committed and the password typed for it; the save of B was dropped,
        // so the row shows A again.
        let typed_for = proxy_address("b.example", 8080);
        let shown = proxy_address("a.example", 8080);
        assert_eq!(
            typed_password_after(Some(&typed_for), &shown, false),
            TypedPassword::Emptied
        );
    }

    #[test]
    fn an_engine_report_changing_the_address_empties_it() {
        let typed_for = proxy_address("a.example", 8080);
        let other_port = proxy_address("a.example", 9090);
        assert_eq!(
            typed_password_after(Some(&typed_for), &other_port, false),
            TypedPassword::Emptied
        );
        // Also when the report leaves the row without a host.
        assert_eq!(
            typed_password_after(Some(&typed_for), &None, false),
            TypedPassword::Emptied
        );
    }

    #[test]
    fn a_host_changed_only_in_case_or_blanks_is_the_same_address() {
        let typed_for = proxy_address("a.example", 8080);
        let shown = proxy_address(" A.Example ", 8080);
        for own_commit in [true, false] {
            assert_eq!(
                typed_password_after(Some(&typed_for), &shown, own_commit),
                kept("a.example", 8080)
            );
        }
    }

    #[test]
    fn an_unchanged_address_keeps_it() {
        let typed_for = proxy_address("a.example", 8080);
        assert_eq!(
            typed_password_after(Some(&typed_for), &typed_for.clone(), false),
            kept("a.example", 8080)
        );
    }

    #[test]
    fn without_a_typed_password_there_is_nothing_to_do() {
        let shown = proxy_address("a.example", 8080);
        for own_commit in [true, false] {
            assert_eq!(
                typed_password_after(None, &shown, own_commit),
                TypedPassword::NoneTyped
            );
        }
    }
}
