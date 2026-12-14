//! The ids handed to new proxy entries. An id is never used twice in a session: an entry
//! whose removal is dropped comes back with its id, and a newer entry must not have taken
//! it meanwhile. So the largest id ever seen or handed out is kept here, for the whole
//! app (it belongs to the settings store) and not in the Connections page, which is
//! taken down whenever the user looks at another page.

use ferrofetch_shared::{next_proxy_id, ProxyEntry};
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct ProxyIds {
    /// The largest id seen in any settings or handed out; it only grows.
    highest_seen: StoredValue<u64>,
}

impl ProxyIds {
    pub fn new() -> Self {
        Self {
            highest_seen: StoredValue::new(0),
        }
    }

    /// Takes note of the ids in `list` (the shown or the confirmed proxies).
    pub fn saw(&self, list: &[ProxyEntry]) {
        if let Some(highest) = list.iter().map(|p| p.id).max() {
            self.raise_to(highest);
        }
    }

    /// An id for a new entry, used by none of `lists` (every list that may still hold an
    /// entry) and never seen before.
    pub fn next(&self, lists: &[&[ProxyEntry]]) -> u64 {
        let id = next_proxy_id(lists, self.highest_seen.get_value());
        self.raise_to(id);
        id
    }

    fn raise_to(&self, id: u64) {
        if id > self.highest_seen.get_value() {
            self.highest_seen.set_value(id);
        }
    }
}
