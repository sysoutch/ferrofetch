//! The Ferrofetch desktop shell: opens the engine, maps the window's commands to engine
//! calls and engine events to window events. No download logic lives here.

pub mod cli;
pub mod commands;
pub mod events;
pub mod navigation;
pub mod shutdown;
pub mod state;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::KeyringSecrets;
use ferrofetch_core::{Engine, EngineConfig};
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::shutdown::{run_bounded, SHUTDOWN_TIMEOUT_SECS};
use crate::state::AppState;

/// Set this to keep the lists and settings somewhere else (tests, a second profile).
const DATA_DIR_ENV: &str = "FERROFETCH_DATA_DIR";

/// Label of the one window in `tauri.conf.json`.
const MAIN_WINDOW: &str = "main";

/// Exit code of a start that failed; any non-zero value tells a caller it did not run.
const EXIT_START_FAILED: i32 = 1;

const START_FAILED_TITLE: &str = "Ferrofetch cannot start";

pub fn run() {
    let context = tauri::generate_context!();
    // The dev server is one of the window's own pages only in a development build.
    let dev_url = if cfg!(dev) {
        context.config().build.dev_url.clone()
    } else {
        None
    };
    let built = tauri::Builder::default()
        // Managed before any plugin can call back, so a second launch finds it even while
        // this one is still starting; its links wait inside `started_engine`.
        .manage(AppState::new())
        // Must be the first plugin: a second launch has to be caught before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            show_main_window(app);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                // Waits if the first launch is still opening its engine.
                if let Some(engine) = state.started_engine().await {
                    cli::add_links_from_args(&engine, &args).await;
                }
            });
        }))
        .plugin(tauri_plugin_dialog::init())
        // The window never leaves the app's own pages (a dropped link, a script).
        .plugin(navigation::guard(dev_url))
        .setup(|app| {
            let data_dir = data_dir(std::env::var_os(DATA_DIR_ENV), app.path().app_data_dir())?;
            app.state::<AppState>().set_data_dir(data_dir.clone());
            let config = EngineConfig {
                data_dir,
                default_download_dir: default_download_dir(app.handle()),
                secrets: Arc::new(KeyringSecrets),
                retry_scale_ms: None,
                registry: Arc::new(Registry::with_builtin()),
            };
            let handle = app.handle().clone();
            let args: Vec<String> = std::env::args().collect();
            // Off the setup thread: the window appears while the lists load, and a
            // failure can show its dialog without blocking the event loop.
            tauri::async_runtime::spawn(start_engine(handle, config, args));
            Ok(())
        })
        .invoke_handler(commands::handler())
        .build(context);

    match built {
        Ok(app) => app.run(on_run_event),
        Err(e) => {
            // Nothing can be shown without a window system; the console is the only place.
            eprintln!("Ferrofetch cannot start: {e}");
            std::process::exit(EXIT_START_FAILED);
        }
    }
}

/// The environment override when it is set and not empty, else Tauri's app data folder.
fn data_dir<E: std::fmt::Display>(
    from_env: Option<OsString>,
    default: Result<PathBuf, E>,
) -> Result<PathBuf, String> {
    match from_env.filter(|v| !v.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => default.map_err(|e| format!("No data folder for Ferrofetch: {e}")),
    }
}

/// The user's Downloads folder, or the home folder on a machine that has none.
fn default_download_dir(app: &AppHandle) -> PathBuf {
    let paths = app.path();
    paths
        .download_dir()
        .or_else(|_| paths.home_dir())
        .unwrap_or_default()
}

async fn start_engine(app: AppHandle, config: EngineConfig, args: Vec<String>) {
    let state = app.state::<AppState>();
    match Engine::open(config).await {
        Ok(engine) => {
            // Subscribe before any command can run, so the first snapshot misses nothing.
            events::start_forwarding(&app, &engine);
            state.publish(engine.clone());
            cli::add_links_from_args(&engine, &args).await;
        }
        Err(e) => {
            state.fail();
            fail_start(&app, e.to_string());
        }
    }
}

/// Opening the engine failed (unreadable settings, a database from a newer version, ...):
/// say why and leave. Starting with an empty engine would hide the user's lists.
fn fail_start(app: &AppHandle, message: String) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.hide();
    }
    let leaving = app.clone();
    app.dialog()
        .message(message)
        .title(START_FAILED_TITLE)
        .kind(MessageDialogKind::Error)
        .show(move |_| {
            leaving.state::<AppState>().allow_exit();
            leaving.exit(EXIT_START_FAILED);
        });
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        // Each step may fail on a window that is going away; none matters then.
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn on_run_event(app: &AppHandle, event: RunEvent) {
    let RunEvent::ExitRequested { api, .. } = event else {
        return;
    };
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // Our own `exit` after the shutdown (or after a failed start) comes through here too.
    if state.exit_allowed() {
        return;
    }
    api.prevent_exit();
    // A second close while the first shutdown is running changes nothing.
    if !state.begin_close() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        // A close during startup waits for the engine to open, then shuts it down; if
        // opening failed, the error dialog is already on its way to exiting.
        if let Some(engine) = state.started_engine().await {
            // Whatever happens to the shutdown, the process ends: the window is already
            // gone, so a stuck exit would leave an invisible process.
            let outcome = run_bounded(
                async move { engine.shutdown().await },
                Duration::from_secs(SHUTDOWN_TIMEOUT_SECS),
            )
            .await;
            if let Some(line) = outcome.message() {
                eprintln!("{line}");
            }
            state.allow_exit();
            app.exit(outcome.exit_code());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_names_the_data_folder_unless_it_is_empty() {
        let default: Result<PathBuf, String> = Ok(PathBuf::from("default"));
        assert_eq!(
            data_dir(Some("custom".into()), default.clone()).unwrap(),
            PathBuf::from("custom")
        );
        assert_eq!(
            data_dir(Some("".into()), default.clone()).unwrap(),
            PathBuf::from("default")
        );
        assert_eq!(data_dir(None, default).unwrap(), PathBuf::from("default"));
        assert!(data_dir::<String>(None, Err("gone".into())).is_err());
    }
}
