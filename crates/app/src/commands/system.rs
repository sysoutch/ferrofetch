//! Commands that touch the machine rather than the engine: open a folder or a finished
//! file, pick a folder or a file, copy a text, report version and data folder. The
//! web view never gets a file or program permission of its own; every path it names is
//! checked here first (`folders.rs` for folders).

use std::path::{Component, Path, PathBuf};

use ferrofetch_shared::{AppInfo, LinkId, LinkState, PathStyle, Snapshot};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;

use super::folders::{known_folders, openable};
use crate::state::AppState;

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: state.data_dir().display().to_string(),
        // Where the installer puts the bundle's resources (`tauri.conf.json`).
        notices_dir: app
            .path()
            .resource_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default(),
        path_style: PathStyle::native(),
    }
}

/// Shows a folder of the lists in the file manager: the download folder, a package's
/// folder, or one inside them, on this computer (`folders::openable`). The decision is
/// made before the folder is looked at, so a refused path is never touched.
#[tauri::command]
pub async fn open_folder(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let snapshot = state.engine().await?.snapshot().await;
    let folder = openable(&path, &known_folders(&snapshot)).map_err(|refusal| refusal.to_string())?;
    let is_folder = tokio::fs::metadata(&folder)
        .await
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if !is_folder {
        return Err(format!("The folder does not exist: {path}"));
    }
    launch(folder).await
}

/// Opens a finished download with the program Windows has for it. The page names the
/// link, never a path: the path is built here from the engine's own list, so the page
/// cannot make the shell start an arbitrary file.
#[tauri::command]
pub async fn open_file(state: State<'_, AppState>, link: LinkId) -> Result<(), String> {
    let snapshot = state.engine().await?.snapshot().await;
    let file = finished_file_path(&snapshot, link)?;
    let exists = tokio::fs::metadata(&file)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false);
    if !exists {
        return Err(format!("The file is no longer there: {}", file.display()));
    }
    launch(file).await
}

/// Copy URL: the shell puts the text on the clipboard, so the clipboard watcher knows
/// it is the app's own and does not add the links again.
#[tauri::command]
pub fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    crate::clipboard::mark_own_copy(&app, text)
}

/// The system folder picker; `None` when the user cancels.
#[tauri::command]
pub async fn pick_folder(app: AppHandle, window: WebviewWindow) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    // The callback form keeps the async runtime free while the dialog is open.
    app.dialog()
        .file()
        .set_parent(&window)
        .pick_folder(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|_| "The folder picker was closed.".to_string())?
    else {
        return Ok(None);
    };
    let folder = picked.into_path().map_err(|e| e.to_string())?;
    Ok(Some(folder.display().to_string()))
}

/// The system file picker (to choose a program, such as the video tool); `None` when
/// the user cancels. Only the chosen path comes back: nothing is started here.
#[tauri::command]
pub async fn pick_file(app: AppHandle, window: WebviewWindow) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    // The callback form keeps the async runtime free while the dialog is open.
    app.dialog()
        .file()
        .set_parent(&window)
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|_| "The file picker was closed.".to_string())?
    else {
        return Ok(None);
    };
    let file = picked.into_path().map_err(|e| e.to_string())?;
    Ok(Some(file.display().to_string()))
}

/// The default-program launch can take a moment on Windows, so it runs off the async
/// threads.
async fn launch(path: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || tauri_plugin_opener::open_path(path, None::<&str>))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Where a finished link's file is: its package's folder plus its name. Fails for a
/// link that is not finished, so the shell never opens a half-written file.
fn finished_file_path(snapshot: &Snapshot, id: LinkId) -> Result<PathBuf, String> {
    let link = snapshot
        .links
        .iter()
        .find(|l| l.id == id)
        .ok_or_else(|| "That link is no longer in the list.".to_string())?;
    if link.state != LinkState::Finished {
        return Err("That download is not finished yet.".into());
    }
    let package = snapshot
        .packages
        .iter()
        .find(|p| p.id == link.package_id)
        .ok_or_else(|| "The package of that link is no longer in the list.".to_string())?;
    // A name is one file name; anything else would leave the package folder.
    let mut parts = Path::new(&link.name).components();
    let single_name = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    );
    if !single_name {
        return Err(format!("The file name is not usable: {}", link.name));
    }
    Ok(Path::new(&package.save_to).join(&link.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::{
        Availability, ExtractState, LinkInfo, ListKind, PackageId, PackageInfo, Priority, RunState,
        Settings,
    };

    fn package(id: u64, save_to: &str) -> PackageInfo {
        PackageInfo {
            id: PackageId(id),
            list: ListKind::Downloads,
            name: "p".into(),
            save_to: save_to.into(),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: None,
            auto_extract: false,
            extract_state: ExtractState::Idle,
            links: vec![],
            added_at: 0,
            finish_announced: false,
            extracted: vec![],
        }
    }

    fn link(id: u64, package: u64, name: &str, state: LinkState) -> LinkInfo {
        LinkInfo {
            id: LinkId(id),
            package_id: PackageId(package),
            url: "http://a.test/x".into(),
            name: name.into(),
            host: "a.test".into(),
            size: None,
            state,
            availability: Availability::Online,
            enabled: true,
            priority: Priority::Default,
            resumable: None,
            checksum: None,
            bytes_loaded: 0,
            speed_bps: 0,
            eta_secs: None,
            connections: 0,
            added_at: 0,
            finished_at: None,
            comment: String::new(),
            pending_intake: None,
            scan_progress: None,
        }
    }

    fn snapshot(links: Vec<LinkInfo>) -> Snapshot {
        Snapshot {
            packages: vec![package(1, "C:\\dl\\pack")],
            links,
            run_state: RunState::Stopped,
            settings: Settings::default(),
            warnings: vec![],
            prompts: vec![],
            secret_store_available: true,
        }
    }

    #[test]
    fn a_finished_link_resolves_to_its_package_folder_and_name() {
        let s = snapshot(vec![link(5, 1, "a.zip", LinkState::Finished)]);
        assert_eq!(
            finished_file_path(&s, LinkId(5)).unwrap(),
            Path::new("C:\\dl\\pack").join("a.zip")
        );
    }

    #[test]
    fn unfinished_missing_and_path_like_names_are_refused() {
        let s = snapshot(vec![
            link(1, 1, "a.zip", LinkState::Downloading),
            link(2, 1, "..\\evil.exe", LinkState::Finished),
            link(3, 1, "sub/evil.exe", LinkState::Finished),
            link(4, 1, "C:\\evil.exe", LinkState::Finished),
            link(6, 9, "orphan.zip", LinkState::Finished),
        ]);
        for id in [1, 2, 3, 4, 6, 99] {
            assert!(finished_file_path(&s, LinkId(id)).is_err(), "link {id}");
        }
    }
}
