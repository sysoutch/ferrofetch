//! Shared server state: the served entries and the request counters.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::behaviour::Behaviour;

pub enum Content {
    File { bytes: Arc<Vec<u8>>, behaviour: Behaviour },
    Page(String),
    /// Answers `302 Found` with this `Location`.
    Redirect(String),
}

pub struct Entry {
    pub content: Content,
    pub hits: u32,
    /// Every request for the path, whatever its method (a check's HEAD included).
    pub requests: u32,
    /// Requests for the path that carried an `Authorization` header.
    pub authorized: u32,
    pub in_flight: u32,
    pub max_parallel: u32,
    /// Body bytes handed to the connection for GETs, so tests can tell a resume from a restart.
    pub served: u64,
    /// Remaining GETs to fail with 503 (from `Behaviour::fail_first`).
    pub fail_remaining: u32,
}

#[derive(Default)]
pub struct Inner {
    pub entries: HashMap<String, Entry>,
    pub in_flight_total: u32,
    pub max_parallel_total: u32,
}

pub type Shared = Arc<Mutex<Inner>>;

/// Keys are stored with a leading slash so `"a.bin"` and `"/a.bin"` mean the same.
pub fn normalise(path: &str) -> String {
    if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

/// Marks one GET response as in flight until it is dropped (body done or connection gone).
pub struct InFlight {
    shared: Shared,
    path: String,
}

impl InFlight {
    pub fn start(shared: &Shared, path: &str) -> Self {
        let mut inner = shared.lock().unwrap();
        inner.in_flight_total += 1;
        inner.max_parallel_total = inner.max_parallel_total.max(inner.in_flight_total);
        if let Some(entry) = inner.entries.get_mut(path) {
            entry.in_flight += 1;
            entry.max_parallel = entry.max_parallel.max(entry.in_flight);
        }
        Self { shared: shared.clone(), path: path.to_string() }
    }
}

impl InFlight {
    /// Counts body bytes as they leave for the client.
    pub fn add_served(&self, n: u64) {
        let mut inner = self.shared.lock().unwrap();
        if let Some(entry) = inner.entries.get_mut(&self.path) {
            entry.served += n;
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut inner = self.shared.lock().unwrap();
        inner.in_flight_total = inner.in_flight_total.saturating_sub(1);
        if let Some(entry) = inner.entries.get_mut(&self.path) {
            entry.in_flight = entry.in_flight.saturating_sub(1);
        }
    }
}
