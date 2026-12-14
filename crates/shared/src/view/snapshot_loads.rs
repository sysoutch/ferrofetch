//! Loading the snapshot (at start and on every resync) without losing or reordering
//! events. At most one load runs; a resync asked for meanwhile runs once after it.
//! Events that arrive while a load runs are held and handed out after the snapshot is
//! applied, so an older snapshot never overwrites a newer event. (Applying an event the
//! snapshot already contains is harmless: upserts and removals repeat cleanly.)

pub struct SnapshotLoads<E> {
    loading: bool,
    /// A resync was asked for while a load ran.
    again: bool,
    held: Vec<E>,
}

/// What to do once a load has ended.
#[derive(Debug, PartialEq)]
pub struct AfterLoad<E> {
    /// Apply these, in order, after the snapshot (or on the old state if it failed).
    pub events: Vec<E>,
    /// Start another load now.
    pub load_again: bool,
}

impl<E> Default for SnapshotLoads<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> SnapshotLoads<E> {
    pub fn new() -> Self {
        Self {
            loading: false,
            again: false,
            held: Vec::new(),
        }
    }

    /// A load is wanted. True: start it now. False: one is running; it will be
    /// started again once that one ends.
    pub fn request(&mut self) -> bool {
        if self.loading {
            self.again = true;
            return false;
        }
        self.loading = true;
        true
    }

    /// An event arrived. `Some`: apply it now. `None`: it is held for after the load.
    pub fn event(&mut self, event: E) -> Option<E> {
        if self.loading {
            self.held.push(event);
            None
        } else {
            Some(event)
        }
    }

    /// The running load ended (its snapshot applied, or it failed).
    pub fn ended(&mut self) -> AfterLoad<E> {
        let events = std::mem::take(&mut self.held);
        let load_again = std::mem::take(&mut self.again);
        // A follow-up load starts at once, so it keeps holding events.
        self.loading = load_again;
        AfterLoad { events, load_again }
    }

    pub fn loading(&self) -> bool {
        self.loading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_wait_for_the_load_and_follow_it() {
        let mut loads = SnapshotLoads::new();
        assert_eq!(loads.event(1), Some(1), "no load: applied at once");
        assert!(loads.request());
        assert!(loads.loading());
        assert_eq!(loads.event(2), None);
        assert_eq!(loads.event(3), None);
        assert_eq!(
            loads.ended(),
            AfterLoad {
                events: vec![2, 3],
                load_again: false
            }
        );
        assert!(!loads.loading());
        assert_eq!(loads.event(4), Some(4));
    }

    #[test]
    fn resyncs_during_a_load_run_once_after_it() {
        let mut loads = SnapshotLoads::new();
        assert!(loads.request());
        assert_eq!(loads.event(1), None);
        assert!(!loads.request(), "one load at a time");
        assert!(!loads.request(), "a second request adds nothing");
        assert_eq!(loads.event(2), None);
        let after = loads.ended();
        assert_eq!(after.events, vec![1, 2]);
        assert!(after.load_again);
        // The second load holds what arrives during it, for after its own snapshot.
        assert!(loads.loading());
        assert_eq!(loads.event(3), None);
        assert_eq!(
            loads.ended(),
            AfterLoad {
                events: vec![3],
                load_again: false
            }
        );
        assert!(!loads.loading());
    }

    #[test]
    fn a_failed_load_still_hands_out_what_it_held() {
        let mut loads = SnapshotLoads::new();
        assert!(loads.request());
        assert_eq!(loads.event(7), None);
        let after = loads.ended();
        assert_eq!(after.events, vec![7]);
        assert!(!after.load_again);
        assert!(loads.request(), "a retry may start");
    }
}
