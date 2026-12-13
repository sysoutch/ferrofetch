//! Test seam: make writes to one target's `.part` fail after a byte budget.
//!
//! Why a registry keyed by target path rather than a field on `DownloadRequest`: the
//! request is a public type every caller builds, and a production field only tests would
//! use does not belong there. This module exists only with the `test-util` feature, which
//! the crate's own tests turn on; a release build contains none of it.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// target -> (bytes still allowed to be written)
static BUDGETS: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// Removes the injected fault when dropped, so one test cannot affect another.
pub struct FaultGuard(PathBuf);

/// Writes into `target`'s `.part` fail with an I/O error once `bytes_allowed` bytes went through.
pub fn fail_writes_after(target: &Path, bytes_allowed: u64) -> FaultGuard {
    BUDGETS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(target.to_path_buf(), bytes_allowed);
    FaultGuard(target.to_path_buf())
}

impl Drop for FaultGuard {
    fn drop(&mut self) {
        if let Some(map) = BUDGETS.lock().unwrap().as_mut() {
            map.remove(&self.0);
        }
    }
}

/// Called by `PartFile::write_at`: spends `len` bytes of the budget or fails.
pub(super) fn check_write(target: &Path, len: usize) -> io::Result<()> {
    let mut guard = BUDGETS.lock().unwrap();
    let Some(left) = guard.as_mut().and_then(|m| m.get_mut(target)) else { return Ok(()) };
    match left.checked_sub(len as u64) {
        Some(rest) => {
            *left = rest;
            Ok(())
        }
        None => Err(io::Error::other("injected disk failure")),
    }
}

/// source path -> pause after each copied block
static SLOW_COPIES: Mutex<Option<HashMap<PathBuf, std::time::Duration>>> = Mutex::new(None);

/// Removes an injected slow copy when dropped.
pub struct SlowCopyGuard(PathBuf);

/// Moving `source` takes the copy path used across volumes (a rename cannot be made
/// slow), pausing `per_block` after each block, so tests can act while a move runs.
pub fn slow_copy(source: &Path, per_block: std::time::Duration) -> SlowCopyGuard {
    SLOW_COPIES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(source.to_path_buf(), per_block);
    SlowCopyGuard(source.to_path_buf())
}

impl Drop for SlowCopyGuard {
    fn drop(&mut self) {
        if let Some(map) = SLOW_COPIES.lock().unwrap().as_mut() {
            map.remove(&self.0);
        }
    }
}

/// The pause injected for copying `source`, if any.
pub(crate) fn copy_pause(source: &Path) -> Option<std::time::Duration> {
    SLOW_COPIES.lock().unwrap().as_ref().and_then(|m| m.get(source).copied())
}
