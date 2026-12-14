//! What the shell itself does about the engine's events, besides passing them to the
//! window: keep its copy of the settings, the tray, notifications and the when-finished
//! action. Fed by the one event subscription in `events.rs`.

use ferrofetch_core::Engine;
use ferrofetch_shared::EngineEvent;
use tauri::{AppHandle, Manager};

use crate::attention;
use crate::notify;
use crate::on_finish::control as on_finish;
use crate::state::AppState;
use crate::tray;

/// The engine just opened (or events were missed): start again from a full snapshot.
pub async fn load(app: &AppHandle, engine: &Engine) {
    let snapshot = engine.snapshot().await;
    app.state::<AppState>().observe_settings(&snapshot.settings);
    tray::started(app, snapshot.run_state, &snapshot.links);
    on_finish::started(app, snapshot.run_state);
}

pub fn on_event(app: &AppHandle, event: &EngineEvent) {
    // First the settings, so everything below decides on the newest ones.
    if let EngineEvent::SettingsChanged(settings) = event {
        app.state::<AppState>().observe_settings(settings);
    }
    if let EngineEvent::Notice(notice) = event {
        notify::on_notice(app, notice);
    }
    tray::on_event(app, event);
    attention::on_event(app, event);
    on_finish::on_event(app, event);
}
