//! Test seam: hold an extraction in the middle of writing an entry, so tests can cancel,
//! remove or shut down while a partial file exists, without guessing at timing.
//!
//! Keyed by the archive's first volume, like `transfer::fault` is keyed by target path,
//! so no production type carries a test-only field. This module exists only with the
//! `test-util` feature, which the crate's own tests turn on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// How often a held extraction looks at whether it was released or cancelled.
const HOLD_POLL: Duration = Duration::from_millis(5);

struct Hold {
    reached: Notify,
    released: AtomicBool,
}

static HOLDS: Mutex<Option<HashMap<PathBuf, Arc<Hold>>>> = Mutex::new(None);

/// Releases the held extraction and removes the seam when dropped.
pub struct HoldGuard {
    archive: PathBuf,
    hold: Arc<Hold>,
}

/// Extracting `archive` (its first volume) stops after the first block of the first entry
/// larger than one block has been written, until the guard is dropped or the extraction
/// is cancelled.
pub fn hold_after_first_block(archive: &Path) -> HoldGuard {
    let hold = Arc::new(Hold { reached: Notify::new(), released: AtomicBool::new(false) });
    HOLDS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(archive.to_path_buf(), hold.clone());
    HoldGuard { archive: archive.to_path_buf(), hold }
}

impl HoldGuard {
    /// Returns once the extraction is being held.
    pub async fn reached(&self) {
        self.hold.reached.notified().await;
    }
}

impl Drop for HoldGuard {
    fn drop(&mut self) {
        self.hold.released.store(true, Ordering::SeqCst);
        if let Some(map) = HOLDS.lock().unwrap().as_mut() {
            map.remove(&self.archive);
        }
    }
}

/// Called by the writer after each block of an entry that is not yet complete: waits
/// while a hold for `archive` is in place (once per hold).
pub(super) fn after_block(archive: &Path, cancel: &CancellationToken) {
    let hold = HOLDS.lock().unwrap().as_mut().and_then(|m| m.remove(archive));
    let Some(hold) = hold else { return };
    // Stores a permit if the test is not waiting yet, so `reached` never misses it.
    hold.reached.notify_one();
    while !hold.released.load(Ordering::SeqCst) && !cancel.is_cancelled() {
        std::thread::sleep(HOLD_POLL);
    }
}
