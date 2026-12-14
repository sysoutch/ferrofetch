//! Commands that touch the machine rather than the engine: open a folder or a finished
//! file, pick a folder, read a dropped link list, report version and data folder. The
//! web view never gets a file or program permission of its own; every path it names is
//! checked here first.

use std::path::{Component, Path, PathBuf};

use ferrofetch_shared::{AppInfo, LinkId, LinkState, Snapshot};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

use crate::state::AppState;

/// The largest link list `read_text_file` reads; anything bigger is not a list of links.
pub const MAX_LINK_FILE_BYTES: u64 = 5 * 1024 * 1024;

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: state.data_dir().display().to_string(),
    }
}

/// Shows an existing folder in the file manager.
#[tauri::command]
pub async fn open_folder(path: String) -> Result<(), String> {
    let folder = PathBuf::from(&path);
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

/// Text of a dropped file (links, one per line or any text holding links).
#[tauri::command]
pub async fn read_text_file(path: String) -> Result<String, String> {
    read_link_file(Path::new(&path)).await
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

async fn read_link_file(path: &Path) -> Result<String, String> {
    let describe = |e: std::io::Error| format!("{}: {e}", path.display());
    let meta = tokio::fs::metadata(path).await.map_err(describe)?;
    if !meta.is_file() {
        return Err(format!("Not a file: {}", path.display()));
    }
    if meta.len() > MAX_LINK_FILE_BYTES {
        return Err(format!(
            "The file is too large for a list of links: {}",
            path.display()
        ));
    }
    // The size can change after the check; the cap holds on what is actually read.
    let mut bytes = Vec::new();
    let file = tokio::fs::File::open(path).await.map_err(describe)?;
    file.take(MAX_LINK_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(describe)?;
    if bytes.len() as u64 > MAX_LINK_FILE_BYTES {
        return Err(format!(
            "The file is too large for a list of links: {}",
            path.display()
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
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

    #[tokio::test]
    async fn text_files_are_read_lossy_and_big_or_missing_ones_refused() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("list.txt");
        std::fs::write(&small, b"http://a.test/x\xff").unwrap();
        assert_eq!(
            read_link_file(&small).await.unwrap(),
            "http://a.test/x\u{fffd}"
        );

        let big = dir.path().join("big.bin");
        std::fs::write(&big, vec![b'a'; MAX_LINK_FILE_BYTES as usize + 1]).unwrap();
        assert!(read_link_file(&big).await.is_err());

        let exact = dir.path().join("exact.txt");
        std::fs::write(&exact, vec![b'a'; MAX_LINK_FILE_BYTES as usize]).unwrap();
        assert!(read_link_file(&exact).await.is_ok());

        assert!(read_link_file(dir.path()).await.is_err());
        assert!(read_link_file(&dir.path().join("none.txt")).await.is_err());
    }
}
