//! What the shell shares between commands, the event forwarder and the close path.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use ferrofetch_core::Engine;
use ferrofetch_shared::Settings;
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
    /// Known only once Tauri's path resolver exists; the state itself is managed earlier
    /// so a second launch can never find it missing.
    data_dir: OnceLock<PathBuf>,
    /// Set by the first close request so a second one cannot start another shutdown.
    closing: AtomicBool,
    /// Set once the engine is shut down (or never opened): the next exit request may pass.
    exit_allowed: AtomicBool,
    /// The engine's settings as last announced, for what the shell decides by itself
    /// (close to tray, clipboard, notifications, the tray menu, when finished). The
    /// defaults until the engine has said otherwise.
    settings: watch::Sender<Settings>,
}

impl AppState {
    pub fn new() -> AppState {
        AppState {
            startup: watch::channel(Startup::Opening).0,
            data_dir: OnceLock::new(),
            closing: AtomicBool::new(false),
            exit_allowed: AtomicBool::new(false),
            settings: watch::channel(Settings::default()).0,
        }
    }

    /// Takes `settings` unless newer ones are known already: the first snapshot and the
    /// events may arrive in either order.
    pub fn observe_settings(&self, settings: &Settings) {
        self.settings.send_if_modified(|current| {
            let newer = settings.revision >= current.revision && current != settings;
            if newer {
                *current = settings.clone();
            }
            newer
        });
    }

    /// The settings now.
    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    pub fn set_data_dir(&self, dir: PathBuf) {
        let _ = self.data_dir.set(dir);
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.get().cloned().unwrap_or_default()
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

    /// Whether quitting has begun (the engine is being shut down).
    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    pub fn allow_exit(&self) {
        self.exit_allowed.store(true, Ordering::SeqCst);
    }

    pub fn exit_allowed(&self) -> bool {
        self.exit_allowed.load(Ordering::SeqCst)
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_close_request_runs_the_shutdown() {
        let state = AppState::new();
        assert!(state.begin_close());
        assert!(!state.begin_close());
    }

    #[test]
    fn older_settings_never_replace_newer_ones() {
        let state = AppState::new();
        let mut newer = Settings {
            revision: 4,
            ..Settings::default()
        };
        newer.tray.close_to_tray = true;
        state.observe_settings(&newer);
        let older = Settings {
            revision: 3,
            ..Settings::default()
        };
        state.observe_settings(&older);
        assert!(state.settings().tray.close_to_tray);
        newer.revision = 5;
        newer.tray.close_to_tray = false;
        state.observe_settings(&newer);
        assert!(!state.settings().tray.close_to_tray);
    }

    #[tokio::test]
    async fn a_failed_start_gives_commands_an_error_instead_of_waiting_forever() {
        let state = AppState::new();
        state.fail();
        assert_eq!(state.engine().await.err().as_deref(), Some(NOT_RUNNING));
    }

    #[tokio::test]
    async fn work_that_arrives_before_the_engine_is_open_waits_and_then_gets_it() {
        use ferrofetch_core::plugins::Registry;
        use ferrofetch_core::storage::MemorySecrets;
        use ferrofetch_core::EngineConfig;
        use std::sync::Arc;
        use std::time::Duration;

        let state = Arc::new(AppState::new());
        let waiting = tokio::spawn({
            let state = state.clone();
            async move { state.started_engine().await.is_some() }
        });
        // Still opening: the second launch's links are held, not dropped or failed.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());

        let dir = tempfile::tempdir().unwrap();
        let engine = ferrofetch_core::Engine::open(EngineConfig {
            data_dir: dir.path().to_path_buf(),
            default_download_dir: dir.path().to_path_buf(),
            secrets: Arc::new(MemorySecrets::default()),
            retry_scale_ms: None,
            registry: Arc::new(Registry::with_builtin()),
        })
        .await
        .unwrap();
        state.publish(engine.clone());
        assert!(waiting.await.unwrap());
        engine.shutdown().await;
    }
}
