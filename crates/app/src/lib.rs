//! The Ferrofetch desktop shell: opens the engine, maps the window's commands to engine
//! calls and engine events to window events, and keeps the app going in the background
//! (tray, clipboard watching, notifications, the when-finished action). No download
//! logic lives here.

pub mod attention;
pub mod cli;
pub mod clipboard;
pub mod commands;
pub mod events;
pub mod exit;
pub mod navigation;
pub mod notify;
pub mod on_finish;
pub mod power;
pub mod reactions;
pub mod shutdown;
pub mod start_failure;
pub mod state;
pub mod tray;
pub mod window;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::KeyringSecrets;
use ferrofetch_core::{Engine, EngineConfig};
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::attention::AttentionState;
use crate::clipboard::ClipboardState;
use crate::on_finish::control::OnFinishControl;
use crate::state::AppState;

/// Set this to keep the lists and settings somewhere else (tests, a second profile).
const DATA_DIR_ENV: &str = "FERROFETCH_DATA_DIR";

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
    // Known before Tauri is: where a start that fails right here is logged.
    let early_data_dir = start_failure::data_dir_without_app(
        std::env::var_os(DATA_DIR_ENV),
        start_failure::data_base(),
        &context.config().identifier,
    );
    let built = tauri::Builder::default()
        // Managed before any plugin can call back, so a second launch finds it even while
        // this one is still starting; its links wait inside `started_engine`.
        .manage(AppState::new())
        .manage(OnFinishControl::new())
        .manage(ClipboardState::default())
        .manage(AttentionState::default())
        // Must be the first plugin: a second launch has to be caught before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            window::show(app, window::ShowBy::User);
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
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        // The window never leaves the app's own pages (a dropped link, a script).
        .plugin(navigation::guard(dev_url))
        .on_window_event(window::on_event)
        .setup({
            let early_data_dir = early_data_dir.clone();
            move |app| {
                // Tauri turns a failed setup into a panic, which a release build shows
                // nobody: said here instead, then the process ends.
                if let Err(e) = set_up(app) {
                    leave_unstarted(&e.to_string(), early_data_dir.as_deref());
                }
                Ok(())
            }
        })
        .invoke_handler(commands::handler())
        .build(context);

    match built {
        Ok(app) => app.run(on_run_event),
        Err(e) => leave_unstarted(&e.to_string(), early_data_dir.as_deref()),
    }
}

/// The start failed before there is a window to say so in: tell the user
/// (`start_failure`) and end the process.
fn leave_unstarted(reason: &str, data_dir: Option<&std::path::Path>) -> ! {
    start_failure::report(reason, data_dir);
    std::process::exit(EXIT_START_FAILED);
}

/// The shell's own start: data folder, window, tray, clipboard watching, and the engine
/// opening in the background.
fn set_up(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = data_dir(std::env::var_os(DATA_DIR_ENV), app.path().app_data_dir())?;
    app.state::<AppState>().set_data_dir(data_dir.clone());
    window::create(app.handle())?;
    tray::create(app.handle())?;
    clipboard::start_polling(app.handle());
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
    window::hide(app);
    tray::remove(app);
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

/// The last window closed (close to tray off): the usual bounded shutdown, then exit.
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
    exit::quit(app);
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
