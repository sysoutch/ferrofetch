//! The one thread that owns the list database. `Store` is synchronous, so it never runs
//! on the async runtime; saves are queued here in order and written one after another.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

use crate::storage::{ChangeSet, Store};

enum Job {
    Save(ChangeSet),
    /// Closes the database, then answers.
    Close(oneshot::Sender<()>),
}

pub(crate) struct Persist {
    tx: Mutex<Option<mpsc::Sender<Job>>>,
    /// Set by a simulated kill: queued saves are dropped instead of written.
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    aborted: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl Persist {
    pub fn start(store: Store) -> Persist {
        let (tx, rx) = mpsc::channel::<Job>();
        let aborted = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let (thread_aborted, thread_error) = (aborted.clone(), last_error.clone());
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
                            if let Some(Err(e)) = store.as_ref().map(|s| s.save_batch(&changes)) {
                                *lock(&thread_error) = Some(e.to_string());
                            }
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
        Persist { tx: Mutex::new(Some(tx)), aborted, last_error }
    }

    pub fn save(&self, changes: ChangeSet) {
        if !changes.is_empty() {
            self.send(Job::Save(changes));
        }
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

    /// The last save that failed, for the snapshot's warnings.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.last_error).clone()
    }

    fn send(&self, job: Job) {
        if let Some(tx) = lock(&self.tx).as_ref() {
            let _ = tx.send(job);
        }
    }
}

/// The guarded values are plain data, consistent even after a panic elsewhere.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
