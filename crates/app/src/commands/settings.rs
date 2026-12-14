//! Commands for the settings and for the logins kept in the credential store.
//! Each one forwards to the engine method of the same name; a credential store that
//! refuses a password is an error for the front end (naming the entry, never the password).

use ferrofetch_shared::Settings;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn update_settings(state: State<'_, AppState>, s: Settings) -> Result<(), String> {
    // A save based on an older revision fails with `SETTINGS_CHANGED_MEANWHILE`, word
    // for word, so the front end can recognise it and try again on the newest settings.
    state
        .engine()
        .await?
        .update_settings(s)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_login(
    state: State<'_, AppState>,
    host: String,
    user: String,
    password: String,
) -> Result<(), String> {
    state.engine().await?.set_login(host, user, password).await.map_err(|e| e.to_string())
}

/// `password: None` deletes the stored password of the proxy at `host:port`.
#[tauri::command]
pub async fn set_proxy_password(
    state: State<'_, AppState>,
    host: String,
    port: u16,
    password: Option<String>,
) -> Result<(), String> {
    state.engine().await?.set_proxy_password(host, port, password).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remove_login(state: State<'_, AppState>, host: String) -> Result<(), String> {
    state.engine().await?.remove_login(host).await.map_err(|e| e.to_string())
}
