//! What the shell shares between commands, the event forwarder and the close path.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use ferrofetch_core::Engine;
use tokio::sync::watch;

/// Shown when a command arrives after opening the engine failed (the shell is about to
/// exit, so the text is rarely seen).
const NOT_RUNNING: &str = "Ferrofetch could not start.";

enum Startup {
    Opening,
    Ready(Engine),
    Failed,
}

pub struct AppState {
    /// The window loads while the engine opens, so commands wait here instead of failing.
    startup: watch::Sender<Startup>,
    data_dir: PathBuf,
    /// Set by the first close request so a second one cannot start another shutdown.
    closing: AtomicBool,
    /// Set once the engine is shut down (or never opened): the next exit request may pass.
    exit_allowed: AtomicBool,
}

impl AppState {
    pub fn new(data_dir: PathBuf) -> AppState {
        AppState {
            startup: watch::channel(Startup::Opening).0,
            data_dir,
            closing: AtomicBool::new(false),
            exit_allowed: AtomicBool::new(false),
        }
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    pub fn publish(&self, engine: Engine) {
        self.startup.send_replace(Startup::Ready(engine));
    }

    pub fn fail(&self) {
        self.startup.send_replace(Startup::Failed);
    }

    /// Waits while the engine is still opening; `None` when opening failed.
    pub async fn started_engine(&self) -> Option<Engine> {
        let mut rx = self.startup.subscribe();
        let done = rx.wait_for(|s| !matches!(s, Startup::Opening)).await.ok()?;
        match &*done {
            Startup::Ready(engine) => Some(engine.clone()),
            _ => None,
        }
    }

    /// The engine for a command; the error text is what the front end shows.
    pub async fn engine(&self) -> Result<Engine, String> {
        self.started_engine()
            .await
            .ok_or_else(|| NOT_RUNNING.to_string())
    }

    /// `true` for the first caller only: that one runs the shutdown.
    pub fn begin_close(&self) -> bool {
        !self.closing.swap(true, Ordering::SeqCst)
    }

    pub fn allow_exit(&self) {
        self.exit_allowed.store(true, Ordering::SeqCst);
    }

    pub fn exit_allowed(&self) -> bool {
        self.exit_allowed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_close_request_runs_the_shutdown() {
        let state = AppState::new(PathBuf::new());
        assert!(state.begin_close());
        assert!(!state.begin_close());
    }

    #[tokio::test]
    async fn a_failed_start_gives_commands_an_error_instead_of_waiting_forever() {
        let state = AppState::new(PathBuf::new());
        state.fail();
        assert_eq!(state.engine().await.err().as_deref(), Some(NOT_RUNNING));
    }
}
