//! Commands that start, pause, stop, reset and retry transfers.
//! Each one forwards to the engine method of the same name.

use ferrofetch_shared::Selection;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn start(state: State<'_, AppState>) -> Result<(), String> {
    state.engine().await?.start().await;
    Ok(())
}

#[tauri::command]
pub async fn stop(state: State<'_, AppState>) -> Result<(), String> {
    state.engine().await?.stop().await;
    Ok(())
}

#[tauri::command]
pub async fn set_paused(state: State<'_, AppState>, paused: bool) -> Result<(), String> {
    state.engine().await?.set_paused(paused).await;
    Ok(())
}

#[tauri::command]
pub async fn stop_after_current(state: State<'_, AppState>, on: bool) -> Result<(), String> {
    state.engine().await?.stop_after_current(on).await;
    Ok(())
}

#[tauri::command]
pub async fn force_start(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.force_start(sel).await;
    Ok(())
}

#[tauri::command]
pub async fn stop_items(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.stop_items(sel).await;
    Ok(())
}

#[tauri::command]
pub async fn reset(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.reset(sel).await;
    Ok(())
}

#[tauri::command]
pub async fn retry(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.retry(sel).await;
    Ok(())
}
