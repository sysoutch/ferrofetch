//! The one thread that owns the list database. `Store` is synchronous, so it never runs
//! on the async runtime; saves are queued here in order and written one after another.
//!
//! A save that fails (a full disk, a file locked past the busy timeout) is not lost:
//! what it named is handed back to the engine task (`take_report`), which marks it
//! changed again, so the next save writes it from the model as it is then.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use ferrofetch_shared::{LinkId, PackageId};
use tokio::sync::oneshot;

use crate::storage::{ChangeSet, StorageError, Store};

/// The error text of a save failed by the test seam.
const INJECTED_SAVE_FAILURE: &str = "injected save failure";

enum Job {
    Save(ChangeSet),
    /// Answers once every save queued before it has been tried.
    Settled(oneshot::Sender<()>),
    /// Closes the database, then answers.
    Close(oneshot::Sender<()>),
}

pub(crate) struct Persist {
    tx: Mutex<Option<mpsc::Sender<Job>>>,
    /// Set by a simulated kill: queued saves are dropped instead of written.
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    aborted: Arc<AtomicBool>,
    health: Arc<Mutex<Health>>,
    /// Test seam: how many of the next saves fail without reaching the database.
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    injected_failures: Arc<AtomicU32>,
}

impl Persist {
    pub fn start(store: Store) -> Persist {
        let (tx, rx) = mpsc::channel::<Job>();
        let aborted = Arc::new(AtomicBool::new(false));
        let health = Arc::new(Mutex::new(Health::default()));
        let injected_failures = Arc::new(AtomicU32::new(0));
        let (thread_aborted, thread_error) = (aborted.clone(), health.clone());
        let thread_failures = injected_failures.clone();
        std::thread::Builder::new()
            .name("ferrofetch-store".into())
            .spawn(move || {
                let mut store = Some(store);
                for job in rx {
                    match job {
                        Job::Save(changes) => {
                            if thread_aborted.load(Ordering::SeqCst) {
                                continue;
                            }
                            let result = match take_injected_failure(&thread_failures) {
                                true => Some(Err(StorageError::Db(INJECTED_SAVE_FAILURE.into()))),
                                false => store.as_ref().map(|s| s.save_batch(&changes)),
                            };
                            match result {
                                Some(Err(e)) => lock(&thread_error).failed(&changes, e.to_string()),
                                Some(Ok(())) => lock(&thread_error).saved(),
                                None => {}
                            }
                        }
                        Job::Settled(done) => {
                            let _ = done.send(());
                        }
                        Job::Close(done) => {
                            // Dropping the store closes the database file.
                            store = None;
                            let _ = done.send(());
                        }
                    }
                }
                drop(store);
            })
            .expect("start the list database thread");
        Persist { tx: Mutex::new(Some(tx)), aborted, health, injected_failures }
    }

    pub fn save(&self, changes: ChangeSet) {
        if !changes.is_empty() {
            self.send(Job::Save(changes));
        }
    }

    /// Returns once every save queued so far has been tried (written or failed).
    pub async fn settled(&self) {
        let (done, wait) = oneshot::channel();
        self.send(Job::Settled(done));
        let _ = wait.await;
    }

    /// Writes what is queued, closes the database and stops the thread.
    pub async fn close(&self) {
        let (done, wait) = oneshot::channel();
        self.send(Job::Close(done));
        // No more jobs after this one: dropping the sender ends the thread.
        lock(&self.tx).take();
        let _ = wait.await;
    }

    #[cfg(feature = "test-util")]
    /// A simulated kill: whatever is still queued is thrown away, then the database is
    /// closed so the same folder can be opened again.
    pub async fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        self.close().await;
    }

    /// Test seam: the next `count` saves fail as a full disk or a locked file would
    /// (`u32::MAX`: every save until set back to 0).
    #[cfg(feature = "test-util")]
    pub fn fail_next_saves(&self, count: u32) {
        self.injected_failures.store(count, Ordering::SeqCst);
    }

    /// Why saving fails at the moment, for the snapshot's warnings; `None` once a save
    /// has worked again.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.health).error.as_deref().map(save_warning)
    }

    /// What the saves tried since the last call left to do: the changes of every
    /// failed save, and the warning to show if saving has just started to fail.
    pub fn take_report(&self) -> SaveReport {
        let mut health = lock(&self.health);
        SaveReport {
            unsaved: std::mem::take(&mut health.unsaved),
            started_failing: health.announce.take().as_deref().map(save_warning),
        }
    }

    fn send(&self, job: Job) {
        if let Some(tx) = lock(&self.tx).as_ref() {
            let _ = tx.send(job);
        }
    }
}

/// What the store thread knows about its saves, read by the engine task.
#[derive(Default)]
struct Health {
    /// Why the last save failed; cleared by the next one that works.
    error: Option<String>,
    /// Set when a save fails after the last one had worked: the one time the user is told.
    announce: Option<String>,
    /// What every failed save since the last report named.
    unsaved: Vec<Unsaved>,
}

impl Health {
    /// A save worked. The problem is over only when no failed save is still waiting to
    /// be taken back: a save queued behind the failed one may work before the retry.
    fn saved(&mut self) {
        if self.unsaved.is_empty() {
            self.error = None;
        }
    }

    fn failed(&mut self, changes: &ChangeSet, error: String) {
        if self.error.is_none() {
            self.announce = Some(error.clone());
        }
        self.error = Some(error);
        self.unsaved.push(Unsaved::of(changes));
    }
}

/// The rows a failed save was about. Only their ids: the retry reads the model as it is
/// then, which may have moved on.
pub(crate) struct Unsaved {
    pub packages: Vec<PackageId>,
    pub links: Vec<LinkId>,
    pub removed_packages: Vec<PackageId>,
    pub removed_links: Vec<LinkId>,
}

impl Unsaved {
    fn of(changes: &ChangeSet) -> Unsaved {
        Unsaved {
            packages: changes.upsert_packages.iter().map(|(p, _)| p.id).collect(),
            links: changes.upsert_links.iter().map(|l| l.id).collect(),
            removed_packages: changes.remove_packages.clone(),
            removed_links: changes.remove_links.clone(),
        }
    }
}

pub(crate) struct SaveReport {
    pub unsaved: Vec<Unsaved>,
    pub started_failing: Option<String>,
}

/// The warning shown while the list cannot be saved.
fn save_warning(error: &str) -> String {
    format!("The download list could not be saved and will be saved again shortly: {error}")
}

/// The guarded values are plain data, consistent even after a panic elsewhere.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether this save is one the test seam fails; `u32::MAX` never counts down.
fn take_injected_failure(left: &AtomicU32) -> bool {
    left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| match n {
        0 => None,
        u32::MAX => Some(u32::MAX),
        n => Some(n - 1),
    })
    .is_ok()
}
