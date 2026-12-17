//! Test seams: make writes to one target's `.part` fail after a byte budget, slow a
//! move down, hold a tool run that has finished before it reports, hold a page's crawl
//! before the tool is asked, or give a deep scan a smaller page budget.
//!
//! Why a registry keyed by target path rather than a field on `DownloadRequest`: the
//! request is a public type every caller builds, and a production field only tests would
//! use does not belong there. This module exists only with the `test-util` feature, which
//! the crate's own tests turn on; a release build contains none of it.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;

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

/// target -> gate a finished tool run of that target waits at before it reports
static FINISH_GATES: Mutex<Option<HashMap<PathBuf, Arc<Semaphore>>>> = Mutex::new(None);

/// Holds the tool run for one target once its file is out, until `release`, so a test
/// can make a stop or a move land exactly as the tool finishes. Dropping it lets go.
pub struct FinishGate {
    target: PathBuf,
    gate: Arc<Semaphore>,
}

/// A run for `target` whose tool has finished waits until the gate is released.
pub fn hold_tool_finish(target: &Path) -> FinishGate {
    let gate = Arc::new(Semaphore::new(0));
    FINISH_GATES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(target.to_path_buf(), gate.clone());
    FinishGate { target: target.to_path_buf(), gate }
}

impl FinishGate {
    /// Lets the held run report.
    pub fn release(&self) {
        self.gate.add_permits(1);
    }
}

impl Drop for FinishGate {
    fn drop(&mut self) {
        if let Some(map) = FINISH_GATES.lock().unwrap().as_mut() {
            map.remove(&self.target);
        }
        // A run still waiting goes on.
        self.gate.close();
    }
}

/// Called by a tool run whose file is out: waits while a gate holds `target`.
pub(crate) async fn tool_finish_gate(target: &Path) {
    let gate = FINISH_GATES.lock().unwrap().as_ref().and_then(|m| m.get(target).cloned());
    if let Some(gate) = gate {
        // Closed when the gate is dropped: then the run goes on as well.
        let _ = gate.acquire().await;
    }
}

/// page (no fragment) -> gate a crawl of that page waits at before it runs the tool
static CRAWL_GATES: Mutex<Option<HashMap<String, Arc<Semaphore>>>> = Mutex::new(None);

/// Holds every crawl of one page before the tool is asked, for as long as it lives, so
/// a test can make a kill land while the crawl surely has not ended. Dropping it lets
/// a crawl still waiting go on.
pub struct CrawlGate {
    page: String,
    gate: Arc<Semaphore>,
}

/// Crawls of `page` (its address without a fragment) wait until the gate is dropped.
pub fn hold_crawls(page: &url::Url) -> CrawlGate {
    let gate = Arc::new(Semaphore::new(0));
    let page = page.as_str().to_string();
    CRAWL_GATES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(page.clone(), gate.clone());
    CrawlGate { page, gate }
}

impl Drop for CrawlGate {
    fn drop(&mut self) {
        if let Some(map) = CRAWL_GATES.lock().unwrap().as_mut() {
            map.remove(&self.page);
        }
        self.gate.close();
    }
}

/// Called by a crawl before it asks the tool: waits while a gate holds `page`.
pub(crate) async fn crawl_gate(page: &url::Url) {
    let gate = CRAWL_GATES.lock().unwrap().as_ref().and_then(|m| m.get(page.as_str()).cloned());
    if let Some(gate) = gate {
        // Closed when the gate is dropped: then the crawl goes on as well.
        let _ = gate.acquire().await;
    }
}

/// given page of a deep scan -> most pages that scan reads
static PAGE_BUDGETS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// Removes an injected page budget when dropped.
pub struct PageBudgetGuard(String);

/// A deep scan started from `start` reads at most `pages` pages instead of the real
/// budget, so a test can hit the limit without serving hundreds of pages.
pub fn deep_scan_page_budget(start: &url::Url, pages: usize) -> PageBudgetGuard {
    let start = start.as_str().to_string();
    PAGE_BUDGETS.lock().unwrap().get_or_insert_with(HashMap::new).insert(start.clone(), pages);
    PageBudgetGuard(start)
}

impl Drop for PageBudgetGuard {
    fn drop(&mut self) {
        if let Some(map) = PAGE_BUDGETS.lock().unwrap().as_mut() {
            map.remove(&self.0);
        }
    }
}

/// The page budget injected for a deep scan of `start`, if any.
pub(crate) fn page_budget(start: &url::Url) -> Option<usize> {
    PAGE_BUDGETS.lock().unwrap().as_ref().and_then(|m| m.get(start.as_str()).copied())
}
