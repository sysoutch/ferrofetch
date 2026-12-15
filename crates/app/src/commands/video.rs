//! Commands for the video tool: find it on the PATH, ask it for its version, download it
//! from its release. The page never names a program to start: the version is asked of
//! the path in the engine's settings, and the download only fetches and checks a file.

use std::path::Path;

use ferrofetch_core::tools::{
    find_on_path, install_tool, program_names, release_file_name, tool_version, HttpFetch,
    TOOLS_FOLDER, TOOL_RELEASE_BASE,
};
use ferrofetch_shared::{ToolInstall, ToolProgram};
use tauri::State;

use crate::state::AppState;

/// A debug build fetches the release from here when it is set, so the end-to-end run can
/// serve a release of its own instead of reaching the internet.
#[cfg(debug_assertions)]
const RELEASE_BASE_ENV: &str = "FERROFETCH_TOOL_RELEASE_BASE";

/// Where `program` is on the PATH, if anywhere. Off the main thread: looking through
/// the PATH's folders touches the disk.
#[tauri::command(async)]
pub fn video_tool_detect(program: ToolProgram) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    find_on_path(program_names(program), &path_var).map(|p| p.display().to_string())
}

/// The version of the tool in the settings; `None` while video downloads are off or no
/// tool is set.
#[tauri::command]
pub async fn video_tool_version(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let settings = state.engine().await?.snapshot().await.settings;
    let path = settings.video.tool_path.trim();
    if !settings.video.enabled || path.is_empty() {
        return Ok(None);
    }
    tool_version(Path::new(path)).await.map(Some)
}

/// Downloads the tool's latest release into the data folder's tools folder, through the
/// user's proxy and timeouts, and answers where it is. The settings stay as they are:
/// the page stores the path after asking the user.
#[tauri::command]
pub async fn video_tool_get(state: State<'_, AppState>) -> Result<ToolInstall, String> {
    let engine = state.engine().await?;
    let data_dir = state.data_dir();
    // Known once the engine runs; a relative folder would land wherever the app started.
    if !data_dir.is_absolute() {
        return Err("The data folder is not known yet.".into());
    }
    let client = engine.http_client().await.map_err(|e| e.to_string())?;
    let fetch = HttpFetch::new(client);
    install_tool(&fetch, &release_base(), release_file_name(), &data_dir.join(TOOLS_FOLDER)).await
}

/// Where the app's own downloaded copy of the tool is, if there is one: the page offers
/// "Check for update" only for that copy, never for a program the user chose.
#[tauri::command]
pub async fn video_tool_installed(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let data_dir = state.data_dir();
    // Unknown until the engine runs; a relative folder says nothing about the copy.
    if !data_dir.is_absolute() {
        return Ok(None);
    }
    let path = data_dir.join(TOOLS_FOLDER).join(release_file_name());
    let is_file = tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file());
    Ok(is_file.then(|| path.display().to_string()))
}

#[cfg(debug_assertions)]
fn release_base() -> String {
    match std::env::var(RELEASE_BASE_ENV) {
        Ok(base) if !base.trim().is_empty() => with_slash(base.trim()),
        _ => TOOL_RELEASE_BASE.to_string(),
    }
}

#[cfg(not(debug_assertions))]
fn release_base() -> String {
    TOOL_RELEASE_BASE.to_string()
}

/// The file names are appended to the base, so it must end in a slash.
#[cfg(debug_assertions)]
fn with_slash(base: &str) -> String {
    match base.ends_with('/') {
        true => base.to_string(),
        false => format!("{base}/"),
    }
}

// `with_slash` is part of debug builds only.
#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn the_release_base_ends_in_a_slash() {
        assert!(TOOL_RELEASE_BASE.ends_with('/'));
        assert_eq!(with_slash("http://127.0.0.1:9/r"), "http://127.0.0.1:9/r/");
        assert_eq!(with_slash("http://127.0.0.1:9/r/"), "http://127.0.0.1:9/r/");
    }
}
