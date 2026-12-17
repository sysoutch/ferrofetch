//! Commands that act on the Grabber and Downloads lists and on what is in them.
//! Each one forwards to the engine method of the same name.

use ferrofetch_shared::{
    AddLinksRequest, LinkId, LinkPatch, ListKind, MoveTarget, PackagePatch, Priority, RemoveMode,
    Selection, Snapshot,
};
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn snapshot(state: State<'_, AppState>) -> Result<Snapshot, String> {
    Ok(state.engine().await?.snapshot().await)
}

#[tauri::command]
pub async fn add_links(state: State<'_, AppState>, req: AddLinksRequest) -> Result<(), String> {
    state
        .engine()
        .await?
        .add_links(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn confirm(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state
        .engine()
        .await?
        .confirm(sel)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn scan_page(state: State<'_, AppState>, link: LinkId) -> Result<(), String> {
    state.engine().await?.scan_page(link).await;
    Ok(())
}

// Snake case on the wire, as every other argument name of the page's calls: Tauri would
// otherwise expect `otherSites`.
#[tauri::command(rename_all = "snake_case")]
pub async fn scan_deeper(
    state: State<'_, AppState>,
    link: LinkId,
    depth: u8,
    other_sites: bool,
) -> Result<(), String> {
    state.engine().await?.scan_deeper(link, depth, other_sites).await;
    Ok(())
}

#[tauri::command]
pub async fn cancel_scan(state: State<'_, AppState>, link: LinkId) -> Result<(), String> {
    state.engine().await?.cancel_scan(link).await;
    Ok(())
}

#[tauri::command]
pub async fn download_anyway(state: State<'_, AppState>, link: LinkId) -> Result<(), String> {
    state.engine().await?.download_anyway(link).await;
    Ok(())
}

#[tauri::command]
pub async fn recheck(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.recheck(sel).await;
    Ok(())
}

#[tauri::command]
pub async fn remove(
    state: State<'_, AppState>,
    sel: Selection,
    mode: RemoveMode,
) -> Result<(), String> {
    state.engine().await?.remove(sel, mode).await;
    Ok(())
}

#[tauri::command]
pub async fn set_enabled(
    state: State<'_, AppState>,
    sel: Selection,
    enabled: bool,
) -> Result<(), String> {
    state.engine().await?.set_enabled(sel, enabled).await;
    Ok(())
}

#[tauri::command]
pub async fn set_priority(
    state: State<'_, AppState>,
    sel: Selection,
    p: Priority,
) -> Result<(), String> {
    state.engine().await?.set_priority(sel, p).await;
    Ok(())
}

#[tauri::command]
pub async fn move_items(
    state: State<'_, AppState>,
    sel: Selection,
    to: MoveTarget,
) -> Result<(), String> {
    state.engine().await?.move_items(sel, to).await;
    Ok(())
}

#[tauri::command]
pub async fn sort_list(
    state: State<'_, AppState>,
    list: ListKind,
    column: String,
    ascending: bool,
) -> Result<(), String> {
    state
        .engine()
        .await?
        .sort_list(list, column, ascending)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn update_package(state: State<'_, AppState>, p: PackagePatch) -> Result<(), String> {
    state.engine().await?.update_package(p).await;
    Ok(())
}

#[tauri::command]
pub async fn update_link(state: State<'_, AppState>, p: LinkPatch) -> Result<(), String> {
    state.engine().await?.update_link(p).await;
    Ok(())
}

#[tauri::command]
pub async fn merge_packages(
    state: State<'_, AppState>,
    sel: Selection,
    name: String,
) -> Result<(), String> {
    state.engine().await?.merge_packages(sel, name).await;
    Ok(())
}

#[tauri::command]
pub async fn split_to_new_package(
    state: State<'_, AppState>,
    links: Vec<LinkId>,
    name: String,
) -> Result<(), String> {
    state
        .engine()
        .await?
        .split_to_new_package(links, name)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn extract_now(state: State<'_, AppState>, sel: Selection) -> Result<(), String> {
    state.engine().await?.extract_now(sel).await;
    Ok(())
}
