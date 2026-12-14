//! Bandwidth limiting shared by every transfer: one global speed limit plus pause mode.

mod bucket;

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{watch, Notify};
use tokio::time::Instant;

use crate::constants::PAUSE_TRICKLE_BPS;
use bucket::{Bucket, Take};

struct State {
    limit: Option<u64>,
    paused: bool,
    /// `None` while nothing is limited, so the common case costs one lock and no arithmetic.
    bucket: Option<Bucket>,
}

impl State {
    /// Paused wins over any configured limit, even a lower one: pause means "almost nothing".
    fn effective_rate(&self) -> Option<u64> {
        if self.paused {
            Some(PAUSE_TRICKLE_BPS)
        } else {
            self.limit
        }
    }
}

/// Shared speed limiter every transfer asks before using the network.
pub struct Limiter {
    state: Mutex<State>,
    /// Wakes waiters when the rate changes, so none sleeps out a wait computed for the old one.
    changed: Notify,
    /// The bucket works on offsets from here, which keeps it independent of the real clock.
    origin: Instant,
    /// Whether pause is on, for transfers that cannot trickle (an external tool must be
    /// ended while paused, and started again after).
    paused: watch::Sender<bool>,
}

impl Limiter {
    pub fn unlimited() -> Arc<Limiter> {
        Arc::new(Limiter {
            state: Mutex::new(State { limit: None, paused: false, bucket: None }),
            changed: Notify::new(),
            origin: Instant::now(),
            paused: watch::Sender::new(false),
        })
    }

    /// Sets the total speed for all transfers in bytes per second; `None` removes the limit.
    /// Takes effect on transfers already running.
    pub fn set_limit(&self, bps: Option<u64>) {
        let mut state = self.lock();
        state.limit = bps;
        self.apply_rate(&mut state);
    }

    /// Paused transfers keep trickling at `PAUSE_TRICKLE_BPS` whatever the limit is.
    pub fn set_paused(&self, paused: bool) {
        let mut state = self.lock();
        state.paused = paused;
        self.apply_rate(&mut state);
        // Only a real change wakes the watchers, so a repeated call restarts nothing.
        self.paused.send_if_modified(|now| std::mem::replace(now, paused) != paused);
    }

    /// True while paused; changes when `set_paused` changes it.
    pub fn pause_watch(&self) -> watch::Receiver<bool> {
        self.paused.subscribe()
    }

    /// Waits until `n` bytes may be used. Never waits while unlimited.
    ///
    /// Cancel-safe: tokens are deducted in one step with the grant, so dropping the future
    /// while it sleeps loses nothing. Only a request bigger than the bucket is served in
    /// several grants, and then a drop forfeits at most the pieces already granted.
    pub async fn take(&self, n: usize) {
        let mut left = n;
        while left > 0 {
            // Registered before the state is read, so a change in between still wakes us.
            let changed = self.changed.notified();
            let wait = {
                let mut state = self.lock();
                match state.bucket.as_mut() {
                    None => return,
                    Some(bucket) => match bucket.try_take(left, self.origin.elapsed()) {
                        Take::Granted(got) => {
                            left -= got;
                            continue;
                        }
                        Take::Wait(wait) => wait,
                    },
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = changed => {}
            }
        }
    }

    /// Brings the bucket in line with the effective rate and wakes everyone waiting.
    fn apply_rate(&self, state: &mut State) {
        let now = self.origin.elapsed();
        match (state.effective_rate(), state.bucket.as_mut()) {
            (None, _) => state.bucket = None,
            (Some(rate), Some(bucket)) => bucket.set_rate(rate, now),
            (Some(rate), None) => state.bucket = Some(Bucket::new(rate, now)),
        }
        self.changed.notify_waiters();
    }

    /// A panic elsewhere must not turn every transfer into a panic too; the state is
    /// plain data and stays consistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::constants::READ_BLOCK;

    #[test]
    fn the_pause_watch_follows_pause_and_only_its_changes() {
        let limiter = Limiter::unlimited();
        let mut watch = limiter.pause_watch();
        assert!(!*watch.borrow_and_update());
        limiter.set_paused(true);
        assert!(watch.has_changed().unwrap());
        assert!(*watch.borrow_and_update());
        limiter.set_paused(true);
        assert!(!watch.has_changed().unwrap(), "the same state again is no change");
        limiter.set_limit(Some(1000));
        assert!(!watch.has_changed().unwrap(), "a limit is not a pause");
        limiter.set_paused(false);
        assert!(!*watch.borrow_and_update());
    }

    /// Virtual time: no wall-clock margins, so the assertions are exact.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_take_keeps_the_tokens_it_waited_for() {
        let limiter = Limiter::unlimited();
        // A block needs 16384 / 20000 = 0.82 s of saving up.
        limiter.set_limit(Some(20_000));

        // Half a block has refilled when the take starts waiting for the rest, then is dropped.
        tokio::time::sleep(Duration::from_millis(400)).await;
        let dropped = tokio::time::timeout(Duration::from_millis(100), limiter.take(READ_BLOCK)).await;
        assert!(dropped.is_err(), "the take should still have been waiting");

        // Once the full block has refilled, a new take must be granted without waiting:
        // had the dropped take eaten the partial refill, this would still be short.
        tokio::time::sleep(Duration::from_millis(330)).await;
        let ready = tokio::time::timeout(Duration::from_millis(1), limiter.take(READ_BLOCK)).await;
        assert!(ready.is_ok(), "tokens went missing with the dropped take");

        // And that grant did cost a block: the next one has to wait again.
        let again = tokio::time::timeout(Duration::from_millis(1), limiter.take(READ_BLOCK)).await;
        assert!(again.is_err());
    }
}
