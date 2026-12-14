//! Reads the clipboard every `CLIPBOARD_POLL_MS` while `grabber.clipboard_watch` is on
//! (never while it is off), and hands new link text to the engine's add-links command,
//! the same way a paste in the window does. The app's own Copy URL goes through
//! `mark_own_copy`, so its text is not picked up again.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tokio::time::MissedTickBehavior;

use super::{check_copy_size, ClipboardWatch, CLIPBOARD_POLL_MS};
use crate::cli::default_request;
use crate::state::AppState;

/// The watcher's memory, managed by Tauri.
#[derive(Default)]
pub struct ClipboardState {
    watch: Mutex<ClipboardWatch>,
}

impl ClipboardState {
    fn with<T>(&self, f: impl FnOnce(&mut ClipboardWatch) -> T) -> T {
        f(&mut self.watch.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Starts the polling task; it waits for the engine and runs for the life of the app.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(engine) = app.state::<AppState>().started_engine().await else {
            return;
        };
        let mut clock = tokio::time::interval(Duration::from_millis(CLIPBOARD_POLL_MS));
        // A slow read must not be followed by a burst of reads.
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            clock.tick().await;
            // Quitting: the engine is shutting down, nothing more is added.
            if app.state::<AppState>().closing() {
                return;
            }
            let state = app.state::<ClipboardState>();
            if !app.state::<AppState>().settings().grabber.clipboard_watch {
                state.with(ClipboardWatch::stop);
                continue;
            }
            // The read may wait on another program holding the clipboard. The plugin has
            // no way to learn the text's size first, so a large text is still copied out;
            // `on_read` then treats anything above `MAX_LINK_TEXT_BYTES` as no text (not
            // hashed, not searched, never forwarded).
            let reader = app.clone();
            let read = tokio::task::spawn_blocking(move || reader.clipboard().read_text().ok())
                .await
                .ok()
                .flatten();
            let mut forward = None;
            state.with(|watch| {
                watch.on_read(read.as_deref(), |text| forward = Some(text.to_string()))
            });
            if let (Some(text), false) = (forward, app.state::<AppState>().closing()) {
                // The error says what failed, never the text.
                if let Err(e) = engine.add_links(default_request(text)).await {
                    eprintln!("Links from the clipboard were not added: {e}");
                }
            }
        }
    });
}

/// Puts `text` on the clipboard for the window's Copy URL, as the app's own text.
pub fn mark_own_copy(app: &AppHandle, text: String) -> Result<(), String> {
    check_copy_size(&text)?;
    let state = app.state::<ClipboardState>();
    // Held while writing, so a read in between cannot take the text for the user's.
    state.with(|watch| {
        watch.own(&text);
        app.clipboard().write_text(text).map_err(|e| e.to_string())
    })
}
