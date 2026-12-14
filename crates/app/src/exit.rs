//! The one way the app ends once the engine runs: the window's close (with close to tray
//! off), the tray's Quit and the when-finished action all come here, so each ends with
//! the same bounded shutdown and the same exit codes (`shutdown.rs`).

use std::time::Duration;

use tauri::{AppHandle, Manager};

use crate::shutdown::{run_bounded, SHUTDOWN_TIMEOUT_SECS};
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
        // A quit during startup waits for the engine to open, then shuts it down; if
        // opening failed, the error dialog is already on its way to exiting.
        if let Some(engine) = state.started_engine().await {
            // Whatever happens to the shutdown, the process ends: a stuck exit would
            // leave an invisible process.
            let outcome = run_bounded(
                async move { engine.shutdown().await },
                Duration::from_secs(SHUTDOWN_TIMEOUT_SECS),
            )
            .await;
            if let Some(line) = outcome.message() {
                eprintln!("{line}");
            }
            // Runs even after a timed-out or failed shutdown: the user asked for the
            // machine to sleep or go down, and the engine is built to survive a kill.
            after_shutdown();
            state.allow_exit();
            app.exit(outcome.exit_code());
        }
    });
}
