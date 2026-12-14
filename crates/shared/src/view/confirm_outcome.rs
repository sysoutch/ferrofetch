//! What a confirm in the Link Grabber leaves behind. The engine moves only links that
//! can be downloaded (`movable`, the engine's own rule in `queue/grabber.rs`); the UI
//! tells the user how many of the links it sent stayed and why, counted from the
//! links' state at the moment it sends them.

use crate::{Availability, LinkInfo, LinkState};

/// The engine's rule: only links whose check found them, or could not tell, and whose
/// check has ended, go to Downloads.
pub fn movable(link: &LinkInfo) -> bool {
    matches!(
        link.availability,
        Availability::Online | Availability::Unknown
    ) && link.state != LinkState::Checking
}

/// How many links stay in the Link Grabber, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StayedBehind {
    pub offline: usize,
    pub web_page: usize,
    pub unsupported: usize,
    /// Still being checked (or a page still being scanned).
    pub checking: usize,
}

impl StayedBehind {
    pub fn total(&self) -> usize {
        self.offline + self.web_page + self.unsupported + self.checking
    }
}

/// Counts the links of `sent` that a confirm leaves where they are.
/// A link being checked counts as checking whatever it was before (a page being
/// scanned too); the others by their availability.
pub fn stayed_behind<'a>(sent: impl IntoIterator<Item = &'a LinkInfo>) -> StayedBehind {
    let mut stayed = StayedBehind::default();
    for link in sent.into_iter().filter(|l| !movable(l)) {
        let count = if link.state == LinkState::Checking {
            &mut stayed.checking
        } else {
            match link.availability {
                Availability::Offline => &mut stayed.offline,
                Availability::WebPage => &mut stayed.web_page,
                Availability::Unsupported => &mut stayed.unsupported,
                // Not movable only while checking, counted above.
                Availability::Online | Availability::Unknown => &mut stayed.checking,
            }
        };
        *count += 1;
    }
    stayed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::rows::tests::link;

    #[test]
    fn what_stays_and_why() {
        let with = |availability: Availability, state: LinkState| {
            let mut l = link(1, 1);
            l.availability = availability;
            l.state = state;
            l
        };
        let online = with(Availability::Online, LinkState::Queued);
        let unknown = with(Availability::Unknown, LinkState::Queued);
        let offline = with(Availability::Offline, LinkState::Offline);
        let page = with(Availability::WebPage, LinkState::Queued);
        let unsupported = with(Availability::Unsupported, LinkState::Queued);
        let checking = with(Availability::Unknown, LinkState::Checking);
        // A page being scanned is still being checked, whatever it was before.
        let scanning = with(Availability::WebPage, LinkState::Checking);
        assert!(movable(&online));
        assert!(movable(&unknown));
        for l in [&offline, &page, &unsupported, &checking, &scanning] {
            assert!(!movable(l), "{:?} {:?}", l.availability, l.state);
        }

        let sent = [
            &online,
            &unknown,
            &offline,
            &offline,
            &page,
            &unsupported,
            &checking,
            &scanning,
        ];
        let stayed = stayed_behind(sent);
        assert_eq!(
            stayed,
            StayedBehind {
                offline: 2,
                web_page: 1,
                unsupported: 1,
                checking: 2,
            }
        );
        assert_eq!(stayed.total(), 6);
        // Everything could move: nothing to say.
        assert_eq!(stayed_behind([&online, &unknown]).total(), 0);
        assert_eq!(stayed_behind([]), StayedBehind::default());
    }
}
