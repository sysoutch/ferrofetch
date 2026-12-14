//! Which folders the shell opens in the file manager when the page asks. The page only
//! ever names a folder of the lists, so that is all the shell accepts: the download
//! folder, a package's folder (where its links' files are), or a folder inside one of
//! those. And only on this computer: a network path is refused before anything touches
//! it, since merely looking at `\\server\share` makes Windows log in to that server.

use std::path::{Component, Path, PathBuf, Prefix};

use ferrofetch_shared::Snapshot;

/// Why a folder is not opened; `Display` is what the page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Not a full path, or one that steps back out with `..`.
    NotAFullPath,
    /// A network share (`\\server\share`).
    Network,
    /// Not a folder of the lists.
    NotOfTheLists,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::NotAFullPath => "Only a full folder path can be opened.",
            Refusal::Network => "Folders on a network share are not opened from Ferrofetch.",
            Refusal::NotOfTheLists => {
                "Only the download folder and the folders of your packages can be opened."
            }
        })
    }
}

/// The folders the lists know: the download folder and every package's folder (each
/// link's file lies directly in its package's folder).
pub fn known_folders(snapshot: &Snapshot) -> Vec<PathBuf> {
    std::iter::once(snapshot.settings.general.download_dir.as_str())
        .chain(snapshot.packages.iter().map(|p| p.save_to.as_str()))
        .filter(|folder| !folder.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

/// `path` if it may be opened: a full local path that is one of `known` or lies inside
/// one. Decided from the text of the paths alone; nothing is looked up on disk or on the
/// network, so a refused path is never touched.
pub fn openable(path: &str, known: &[PathBuf]) -> Result<PathBuf, Refusal> {
    let folder = PathBuf::from(path);
    if is_network(&folder) {
        return Err(Refusal::Network);
    }
    let steps_back = folder.components().any(|c| matches!(c, Component::ParentDir));
    if !folder.is_absolute() || steps_back {
        return Err(Refusal::NotAFullPath);
    }
    let inside_known = known
        .iter()
        // A known folder on a share is no reason to open a share.
        .filter(|root| !is_network(root) && root.is_absolute())
        .any(|root| is_inside(&folder, root));
    match inside_known {
        true => Ok(folder),
        false => Err(Refusal::NotOfTheLists),
    }
}

/// A path on another machine: `\\server\share` (also in its long form
/// `\\?\UNC\server\share`), or the same written with forward slashes. Device paths
/// (`\\.\...`) are refused with them: they are never a folder of the lists.
fn is_network(path: &Path) -> bool {
    let by_prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..))
        }
        _ => false,
    };
    // On every system: two leading separators never start a local folder of the lists.
    let text = path.to_string_lossy();
    let doubled = text.starts_with("\\\\") || text.starts_with("//");
    let verbatim_disk = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))
    );
    by_prefix || (doubled && !verbatim_disk)
}

/// Whether `folder` is `root` or lies inside it, component by component (so `D:\dl2` is
/// not inside `D:\dl`). Letter case does not matter on Windows.
fn is_inside(folder: &Path, root: &Path) -> bool {
    let mut folder = folder.components();
    root.components().all(|wanted| folder.next().is_some_and(|got| same_component(got, wanted)))
}

fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    match cfg!(windows) {
        true => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
        false => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full local paths as this system writes them.
    fn local(parts: &[&str]) -> String {
        let root = if cfg!(windows) { "D:\\" } else { "/" };
        let mut path = PathBuf::from(root);
        path.extend(parts);
        path.display().to_string()
    }

    fn known() -> Vec<PathBuf> {
        vec![PathBuf::from(local(&["Downloads"])), PathBuf::from(local(&["media", "films"]))]
    }

    #[test]
    fn the_download_folder_a_package_folder_and_what_lies_inside_are_opened() {
        for path in [
            local(&["Downloads"]),
            local(&["Downloads", "holiday", "extracted"]),
            local(&["media", "films"]),
            local(&["media", "films", "2026"]),
        ] {
            assert_eq!(openable(&path, &known()), Ok(PathBuf::from(&path)), "{path}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for path in [
            local(&["media"]),
            local(&["Downloads2"]),
            local(&["Windows", "System32"]),
            local(&[]),
        ] {
            assert_eq!(openable(&path, &known()), Err(Refusal::NotOfTheLists), "{path}");
        }
    }

    #[test]
    fn paths_that_are_not_full_or_step_back_are_refused() {
        let back = PathBuf::from(local(&["Downloads"])).join("..").join("secret");
        for path in ["Downloads".to_string(), String::new(), ".".into(), back.display().to_string()] {
            assert_eq!(openable(&path, &known()), Err(Refusal::NotAFullPath), "{path}");
        }
    }

    #[test]
    fn network_paths_are_refused_even_when_a_package_is_saved_there() {
        let mut known = known();
        known.push(PathBuf::from("\\\\nas\\share\\dl"));
        for path in [
            "\\\\nas\\share\\dl",
            "\\\\nas\\share\\dl\\sub",
            "\\\\evil.example\\x",
            "//evil.example/x",
            "\\\\?\\UNC\\evil.example\\x",
            "\\\\.\\pipe\\x",
        ] {
            assert_eq!(openable(path, &known), Err(Refusal::Network), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn letter_case_does_not_matter_on_windows_and_a_long_form_drive_path_is_local() {
        assert!(openable("d:\\downloads\\Sub", &known()).is_ok());
        assert!(openable("\\\\?\\D:\\Downloads", &[PathBuf::from("\\\\?\\D:\\Downloads")]).is_ok());
        // `D:relative` and `\rooted` depend on the current drive or folder.
        assert_eq!(openable("D:Downloads", &known()), Err(Refusal::NotAFullPath));
        assert_eq!(openable("\\Downloads", &known()), Err(Refusal::NotAFullPath));
    }

    #[test]
    fn the_known_folders_are_the_download_folder_and_every_package_folder() {
        use ferrofetch_shared::{ExtractState, ListKind, PackageId, PackageInfo, Priority, RunState, Settings};
        let package = |id: u64, save_to: &str| PackageInfo {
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
        };
        let mut settings = Settings::default();
        settings.general.download_dir = local(&["Downloads"]);
        let snapshot = Snapshot {
            packages: vec![package(1, &local(&["media", "films"])), package(2, "  ")],
            links: vec![],
            run_state: RunState::Stopped,
            settings,
            warnings: vec![],
            prompts: vec![],
            secret_store_available: true,
        };
        assert_eq!(known_folders(&snapshot), known());
    }
}
