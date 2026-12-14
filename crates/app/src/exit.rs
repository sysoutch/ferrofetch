//! The one way the app ends once the engine runs: the window's close (with close to tray
//! off), the tray's Quit and the when-finished action all come here, so each ends with
//! the same bounded shutdown and the same exit codes (`shutdown.rs`).

use std::time::Duration;

use tauri::{AppHandle, Manager};

use ferrofetch_core::Engine;

use crate::shutdown::{run_bounded, Outcome, SHUTDOWN_TIMEOUT_SECS};
use crate::state::AppState;
use crate::tray;
use crate::window;

/// Shuts the engine down (bounded) and exits. Only the first call does anything.
pub fn quit(app: &AppHandle) {
    quit_then(app, || {});
}

/// As `quit`, and runs `after_shutdown` once the engine is down, just before the
/// process exits (the when-finished Sleep or Shutdown).
pub fn quit_then(app: &AppHandle, after_shutdown: impl FnOnce() + Send + 'static) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // A second request while the first shutdown is running changes nothing.
    if !state.begin_close() {
        return;
    }
    // The app is leaving: nothing to see while the engine finishes its work, and no
    // icon left behind in the notification area.
    window::hide(app);
    tray::remove(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let limit = Duration::from_secs(SHUTDOWN_TIMEOUT_SECS);
        // A quit during startup waits for the engine to open, then shuts it down. Both
        // waits are bounded: whatever happens, the process ends, since a stuck exit
        // would leave an invisible process.
        let outcome = match opened_within(&state, limit).await {
            Opened::Engine(engine) => run_bounded(async move { engine.shutdown().await }, limit).await,
            // The error dialog of the failed start is already on its way to exiting.
            Opened::Failed => return,
            // Still opening after the whole wait: there is no engine to shut down.
            Opened::Never => Outcome::TimedOut,
        };
        if let Some(line) = outcome.message() {
            eprintln!("{line}");
        }
        // Runs even after a timed-out or failed shutdown: the user asked for the
        // machine to sleep or go down, and the engine is built to survive a kill.
        after_shutdown();
        state.allow_exit();
        app.exit(outcome.exit_code());
    });
}

/// How the wait for the engine to open ended.
pub enum Opened {
    Engine(Engine),
    /// Opening failed.
    Failed,
    /// Still opening when the wait ran out (a data folder on a drive that hangs).
    Never,
}

/// Waits at most `limit` for the engine to have opened or failed to.
pub async fn opened_within(state: &AppState, limit: Duration) -> Opened {
    match tokio::time::timeout(limit, state.started_engine()).await {
        Ok(Some(engine)) => Opened::Engine(engine),
        Ok(None) => Opened::Failed,
        Err(_) => Opened::Never,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(SHUTDOWN_TIMEOUT_SECS);

    #[tokio::test(start_paused = true)]
    async fn a_close_while_the_engine_never_finishes_opening_gives_up_after_the_bounded_wait() {
        let state = AppState::new();
        let waited = tokio::time::Instant::now();
        assert!(matches!(opened_within(&state, LIMIT).await, Opened::Never));
        assert_eq!(waited.elapsed(), LIMIT, "the whole bounded wait, and no longer");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_start_is_known_at_once() {
        let state = AppState::new();
        state.fail();
        assert!(matches!(opened_within(&state, LIMIT).await, Opened::Failed));
    }

    #[tokio::test]
    async fn an_engine_that_opens_during_the_wait_is_handed_over() {
        use ferrofetch_core::plugins::Registry;
        use ferrofetch_core::storage::MemorySecrets;
        use ferrofetch_core::EngineConfig;
        use std::sync::Arc;

        let state = Arc::new(AppState::new());
        let waiting = tokio::spawn({
            let state = state.clone();
            async move { opened_within(&state, LIMIT).await }
        });
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(EngineConfig {
            data_dir: dir.path().to_path_buf(),
            default_download_dir: dir.path().to_path_buf(),
            secrets: Arc::new(MemorySecrets::default()),
            retry_scale_ms: None,
            registry: Arc::new(Registry::with_builtin()),
        })
        .await
        .unwrap();
        state.publish(engine.clone());
        assert!(matches!(waiting.await.unwrap(), Opened::Engine(_)));
        engine.shutdown().await;
    }
}
