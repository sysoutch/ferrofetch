//! Ending the engine when the app closes, bounded so the process always exits.

use std::future::Future;
use std::time::Duration;

/// Longest wait for the engine's shutdown after a close. The engine is built to survive
/// a kill, so cutting a stuck shutdown short costs at most the last unsaved seconds of
/// progress, while waiting forever would leave an invisible process nobody can reach.
pub const SHUTDOWN_TIMEOUT_SECS: u64 = 60;

pub const EXIT_OK: i32 = 0;
pub const EXIT_SHUTDOWN_TIMED_OUT: i32 = 2;
pub const EXIT_SHUTDOWN_PANICKED: i32 = 3;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    Finished,
    TimedOut,
    Panicked,
}

impl Outcome {
    pub fn exit_code(self) -> i32 {
        match self {
            Outcome::Finished => EXIT_OK,
            Outcome::TimedOut => EXIT_SHUTDOWN_TIMED_OUT,
            Outcome::Panicked => EXIT_SHUTDOWN_PANICKED,
        }
    }

    /// The one line for stderr; nothing for a normal shutdown.
    pub fn message(self) -> Option<&'static str> {
        match self {
            Outcome::Finished => None,
            Outcome::TimedOut => {
                Some("Ferrofetch: shutdown did not finish in time; exiting anyway.")
            }
            Outcome::Panicked => Some("Ferrofetch: shutdown failed with a panic; exiting anyway."),
        }
    }
}

/// Runs `shutdown` in its own task (so a panic is caught, not propagated) and waits at
/// most `limit` for it.
pub async fn run_bounded<F>(shutdown: F, limit: Duration) -> Outcome
where
    F: Future<Output = ()> + Send + 'static,
{
    match tokio::time::timeout(limit, tokio::spawn(shutdown)).await {
        Ok(Ok(())) => Outcome::Finished,
        Ok(Err(_)) => Outcome::Panicked,
        Err(_) => Outcome::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(SHUTDOWN_TIMEOUT_SECS);

    #[tokio::test(start_paused = true)]
    async fn a_shutdown_that_never_ends_times_out_without_real_waiting() {
        let outcome = run_bounded(std::future::pending(), LIMIT).await;
        assert_eq!(outcome, Outcome::TimedOut);
        assert_eq!(outcome.exit_code(), EXIT_SHUTDOWN_TIMED_OUT);
        assert!(outcome.message().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_shutdown_is_reported_not_propagated() {
        let outcome = run_bounded(async { panic!("shutdown failed") }, LIMIT).await;
        assert_eq!(outcome, Outcome::Panicked);
        assert_eq!(outcome.exit_code(), EXIT_SHUTDOWN_PANICKED);
    }

    #[tokio::test(start_paused = true)]
    async fn a_shutdown_that_completes_exits_with_zero_and_no_message() {
        let outcome = run_bounded(async {}, LIMIT).await;
        assert_eq!(outcome, Outcome::Finished);
        assert_eq!(outcome.exit_code(), EXIT_OK);
        assert_eq!(outcome.message(), None);
    }
}
