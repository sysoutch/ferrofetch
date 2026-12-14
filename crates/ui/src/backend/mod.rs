//! The one door to the desktop shell. Nothing outside this folder touches
//! `window.__TAURI__`: components call the typed wrappers in `commands`, and the state
//! layer receives events through `Backend::on_event`.

mod commands;
mod mock;
mod tauri;

use std::cell::OnceCell;
use std::rc::Rc;

use async_trait::async_trait;
use ferrofetch_shared::{Countdown, EngineEvent, COMMAND_NAMES};
use serde_json::Value;

pub use commands::*;

/// What the front end needs from whoever runs the engine.
#[async_trait(?Send)]
pub trait Backend {
    /// Invokes `cmd` with its named arguments; the result is the command's return value.
    async fn call(&self, cmd: &'static str, args: Value) -> Result<Value, String>;

    /// Registers a handler for every engine event, for the life of the app.
    fn on_event(&self, f: Box<dyn Fn(EngineEvent)>);

    /// Registers a handler for "events were missed, reload the snapshot". Only the real
    /// shell can miss events; the default never calls `f`.
    fn on_resync(&self, f: Box<dyn Fn()>) {
        let _ = f;
    }

    /// Registers a handler for the when-finished countdown (`EVENT_COUNTDOWN`), for the
    /// life of the app.
    fn on_countdown(&self, f: Box<dyn Fn(Countdown)>);
}

thread_local! {
    /// Chosen once: the page never gains or loses the shell while it runs.
    static BACKEND: OnceCell<Rc<dyn Backend>> = const { OnceCell::new() };
}

/// The shell when the page runs inside Ferrofetch's window, otherwise the in-browser
/// mock (for `trunk serve`). The mock cannot be chosen when `window.__TAURI__` exists.
pub fn backend() -> Rc<dyn Backend> {
    BACKEND.with(|cell| {
        cell.get_or_init(|| {
            if tauri::is_available() {
                Rc::new(tauri::TauriBackend::new())
            } else {
                mock::create()
            }
        })
        .clone()
    })
}

/// A wrong command name is a programming error; the shell would only answer with a
/// vague "command not found", so debug builds stop right here instead.
fn check_command(cmd: &str) {
    debug_assert!(
        COMMAND_NAMES.contains(&cmd),
        "`{cmd}` is not in ferrofetch_shared::COMMAND_NAMES"
    );
}
