//! The one door to the desktop shell. Nothing outside this folder touches
//! `window.__TAURI__`: components call the typed wrappers in `commands`, and the state
//! layer receives events through `Backend::on_event`.

mod commands;
mod mock;
mod tauri;

use std::cell::OnceCell;
use std::rc::Rc;

use async_trait::async_trait;
use ferrofetch_shared::{EngineEvent, COMMAND_NAMES};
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

    /// Registers a handler for files dropped on the window, by their paths. Only the
    /// real shell delivers drops this way (its web view takes file drops before the
    /// page sees them); in a browser the page's own drop event carries the files, and
    /// the default never calls `f`.
    fn on_file_drop(&self, f: Box<dyn Fn(Vec<String>)>) {
        let _ = f;
    }

    /// Registers a handler told when files are dragged over the window (`true`) and
    /// when they leave or are dropped (`false`), for the drop hint. Like
    /// `on_file_drop`, only the real shell calls it.
    fn on_file_hover(&self, f: Box<dyn Fn(bool)>) {
        let _ = f;
    }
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
