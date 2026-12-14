//! The wait before a when-finished Sleep or Shutdown: one tick a second down to zero,
//! unless it is cancelled first.

use std::time::Duration;

use tokio::sync::watch;

const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Zero was reached without a cancel: the action may run.
    Elapsed,
    Cancelled,
}

/// Calls `tick` with the seconds left (`seconds` first, `0` last), one second apart.
/// Ends early as `Cancelled` once `cancel` holds `true`, or when its sender is gone:
/// without someone who could still cancel, nothing as drastic as a shutdown may run.
pub async fn count_down(
    seconds: u32,
    cancel: &mut watch::Receiver<bool>,
    mut tick: impl FnMut(u32),
) -> Ended {
    for left in (0..=seconds).rev() {
        if cancelled(cancel) {
            return Ended::Cancelled;
        }
        tick(left);
        if left == 0 {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep(TICK) => {}
            // `Err`: the sender is gone, which counts as a cancel too.
            _ = cancel.wait_for(|c| *c) => return Ended::Cancelled,
        }
    }
    Ended::Elapsed
}

fn cancelled(cancel: &watch::Receiver<bool>) -> bool {
    *cancel.borrow() || cancel.has_changed().is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[tokio::test(start_paused = true)]
    async fn it_counts_every_second_down_to_zero() {
        let (_tx, mut rx) = watch::channel(false);
        let mut seen = Vec::new();
        let ended = count_down(3, &mut rx, |s| seen.push(s)).await;
        assert_eq!(ended, Ended::Elapsed);
        assert_eq!(seen, [3, 2, 1, 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_stops_it_before_zero() {
        let (tx, mut rx) = watch::channel(false);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn({
            let seen = Arc::clone(&seen);
            async move { count_down(60, &mut rx, |s| seen.lock().unwrap().push(s)).await }
        });
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        tx.send_replace(true);
        assert_eq!(task.await.unwrap(), Ended::Cancelled);
        assert_eq!(*seen.lock().unwrap(), [60, 59, 58]);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_left_to_cancel_counts_as_cancelled() {
        let (tx, mut rx) = watch::channel(false);
        drop(tx);
        assert_eq!(count_down(60, &mut rx, |_| {}).await, Ended::Cancelled);
    }
}
