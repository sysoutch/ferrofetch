//! The password store as the engine reads it: every read passes through here, so the
//! engine task learns the moment the store stops answering (or answers again) without
//! any reader having to say so. Writes are passed on untouched: a refused write is the
//! caller's to report, and says nothing certain about the store as a whole.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::mpsc::WeakUnboundedSender;

use super::{Internal, Msg};
use crate::storage::{Result, SecretStore};

/// Read once after the engine has opened, so the settings pages know from the start
/// whether passwords can be kept. Never written.
pub(crate) const PROBE_KEY: &str = "probe:availability";

pub(crate) struct WatchedSecrets {
    store: Arc<dyn SecretStore>,
    /// The last read failed. Kept here so that only a change is reported: a hundred
    /// links reading a dead store are one message, not a hundred.
    down: AtomicBool,
    report: WeakUnboundedSender<Msg>,
}

impl WatchedSecrets {
    pub fn new(store: Arc<dyn SecretStore>, report: WeakUnboundedSender<Msg>) -> WatchedSecrets {
        WatchedSecrets { store, down: AtomicBool::new(false), report }
    }

    fn tell(&self, problem: Option<String>) {
        if let Some(tx) = self.report.upgrade() {
            let _ = tx.send(Msg::Internal(Internal::SecretStore { problem }));
        }
    }
}

impl SecretStore for WatchedSecrets {
    fn read(&self, key: &str) -> Result<Option<String>> {
        let result = self.store.read(key);
        match &result {
            // The error names the entry (a host or proxy address), never a password.
            Err(e) if !self.down.swap(true, Ordering::SeqCst) => self.tell(Some(e.to_string())),
            Ok(_) if self.down.swap(false, Ordering::SeqCst) => self.tell(None),
            _ => {}
        }
        result
    }

    fn set(&self, key: &str, password: &str) -> Result<()> {
        self.store.set(key, password)
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.store.delete(key)
    }
}
