//! Which file the release offers for this system, what the programs are called here,
//! and finding them on the PATH.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ferrofetch_shared::ToolProgram;

/// The release's single-file build for Windows.
const RELEASE_WINDOWS: &str = "yt-dlp.exe";
/// The release's build for macOS (Intel and Apple silicon alike).
const RELEASE_MACOS: &str = "yt-dlp_macos";
/// The release's build for 64-bit ARM Linux.
const RELEASE_LINUX_ARM: &str = "yt-dlp_linux_aarch64";
/// The release's build for other Linux systems (x86-64).
const RELEASE_LINUX: &str = "yt-dlp_linux";

/// The release file that runs on this system.
pub fn release_file_name() -> &'static str {
    // `cfg!` keeps every branch compiled on every platform, so none can rot unseen.
    if cfg!(windows) {
        RELEASE_WINDOWS
    } else if cfg!(target_os = "macos") {
        RELEASE_MACOS
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        RELEASE_LINUX_ARM
    } else {
        RELEASE_LINUX
    }
}

/// The names `program` has on the PATH of this system.
pub fn program_names(program: ToolProgram) -> &'static [&'static str] {
    match (program, cfg!(windows)) {
        (ToolProgram::YtDlp, true) => &["yt-dlp.exe"],
        (ToolProgram::Ffmpeg, true) => &["ffmpeg.exe"],
        (ToolProgram::YtDlp, false) => &["yt-dlp"],
        (ToolProgram::Ffmpeg, false) => &["ffmpeg"],
    }
}

/// The first existing file named one of `names` in the folders of `path_var` (a PATH
/// value), folder by folder. Entries that are empty, `.` or relative are skipped: they
/// mean the current folder, and a program found there would be whatever happens to lie
/// in it, not an installed one.
pub fn find_on_path(names: &[&str], path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|dir| usable_dir(dir))
        .find_map(|dir| names.iter().map(|name| dir.join(name)).find(|file| file.is_file()))
}

fn usable_dir(dir: &Path) -> bool {
    !dir.as_os_str().is_empty() && dir.is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_on_path_never_looks_in_the_current_folder() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("tool.exe"), b"x").unwrap();
        let relative = Path::new("rel").join("dir");
        let entries = [Path::new(""), Path::new("."), &relative, b.path(), a.path()];
        let path = std::env::join_paths(entries).unwrap();
        assert_eq!(find_on_path(&["tool.exe"], &path), Some(a.path().join("tool.exe")));

        // A file that is in the test's current folder (the crate's own folder) is not
        // found through the entries that stand for that folder.
        let here = "Cargo.toml";
        assert!(Path::new(here).is_file(), "the test runs in the crate's folder");
        let current = std::env::join_paths([Path::new(""), Path::new(".")]).unwrap();
        assert_eq!(find_on_path(&[here], &current), None);
    }

    #[test]
    fn the_names_fit_the_platform() {
        let names = [program_names(ToolProgram::YtDlp), program_names(ToolProgram::Ffmpeg)];
        if cfg!(windows) {
            assert_eq!(names, [&["yt-dlp.exe"][..], &["ffmpeg.exe"][..]]);
            assert_eq!(release_file_name(), "yt-dlp.exe");
        } else {
            assert_eq!(names, [&["yt-dlp"][..], &["ffmpeg"][..]]);
            assert!(release_file_name().starts_with("yt-dlp_"));
        }
    }
}
