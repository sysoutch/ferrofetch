//! The only way an entry name inside an archive becomes a path on disk, and the checks
//! that keep a write inside the target folder even when links already sit there.
//!
//! Archive entry names are untrusted: a crafted archive can name `..\..\evil.exe`, an
//! absolute path, a drive, a device (`CON`) or a name Windows silently changes (a trailing
//! dot or space). `safe_join` refuses all of those instead of trying to repair them, so a
//! refused entry is reported and nothing is written for it.

use std::io;
use std::path::{Path, PathBuf};

use crate::constants::{FORBIDDEN_NAME_CHARS, RESERVED_DEVICE_NAMES};

/// Below this, a character is a control character, which no file name may contain.
const FIRST_PRINTABLE: char = ' ';

/// Console devices, reserved like `CON` but missing from the shared list of names that
/// file names are cleaned of.
const CONSOLE_DEVICE_NAMES: &[&str] = &["CONIN$", "CONOUT$"];

/// Device names Windows also accepts with a superscript digit (`COM¹`).
const SUPERSCRIPT_DEVICE_PREFIXES: &[&str] = &["COM", "LPT"];
const SUPERSCRIPT_DIGITS: &[char] = &['\u{b9}', '\u{b2}', '\u{b3}'];

/// `root` joined with the entry's path, or `None` when the name is absolute, names a
/// drive or a UNC share, has a `..` component, or has a component that is reserved on
/// Windows, contains a character Windows forbids, or ends in a dot or a space. Both `/`
/// and `\` separate components; empty and `.` components are dropped. A name with no
/// component left is refused too.
pub fn safe_join(root: &Path, entry: &str) -> Option<PathBuf> {
    let normalised = entry.replace('\\', "/");
    // Absolute (`/x`), UNC (`//server`) and device paths (`//?/C:`) all start here.
    if normalised.starts_with('/') {
        return None;
    }
    let mut out = root.to_path_buf();
    let mut any = false;
    for part in normalised.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if !component_is_safe(part) {
            return None;
        }
        out.push(part);
        any = true;
    }
    any.then_some(out)
}

/// One path component: not `..`, no forbidden or control character (`:` among them, so
/// no drive letter and no alternate data stream), no trailing dot or space, not a device.
fn component_is_safe(part: &str) -> bool {
    part != ".."
        && !part.chars().any(|c| c < FIRST_PRINTABLE || FORBIDDEN_NAME_CHARS.contains(&c))
        && !part.ends_with('.')
        && !part.ends_with(' ')
        && !is_reserved_device(part)
}

/// `CON`, `con.txt`, `Com1.log`, `LPT¹` ...: Windows opens the device instead of a file,
/// whatever the extension.
fn is_reserved_device(part: &str) -> bool {
    let base = part.split('.').next().unwrap_or(part).trim_end();
    if RESERVED_DEVICE_NAMES.iter().chain(CONSOLE_DEVICE_NAMES).any(|r| r.eq_ignore_ascii_case(base)) {
        return true;
    }
    let mut chars = base.chars();
    let last = chars.next_back();
    let prefix = chars.as_str();
    last.is_some_and(|c| SUPERSCRIPT_DIGITS.contains(&c))
        && SUPERSCRIPT_DEVICE_PREFIXES.iter().any(|p| p.eq_ignore_ascii_case(prefix))
}

/// Whether a relative entry name is only the target folder itself (`./`, `.`): a folder
/// entry like that is harmless and needs nothing done.
pub(super) fn names_the_root(entry: &str) -> bool {
    let normalised = entry.replace('\\', "/");
    !normalised.starts_with('/') && normalised.split('/').all(|part| part.is_empty() || part == ".")
}

/// How preparing the folder of an entry went.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Prepared {
    Ready,
    /// A component on the way is a symlink, junction or other reparse point: writing
    /// through it could land outside the target folder, so the entry is refused.
    ThroughLink,
}

/// Creates the folders from `root` (which must lie on `dir`'s path; `safe_join` made it
/// so) down to `dir`, one level at a time, without following links: every component
/// below `root` that exists must be a real folder. `root` itself is the user's chosen
/// folder and is trusted, links included.
pub(super) fn prepare_dir(root: &Path, dir: &Path) -> io::Result<Prepared> {
    std::fs::create_dir_all(root)?;
    let rel = dir.strip_prefix(root).map_err(|_| {
        io::Error::other(format!("{} is not inside {}", dir.display(), root.display()))
    })?;
    let mut current = root.to_path_buf();
    for part in rel.components() {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if is_link(&meta) => return Ok(Prepared::ThroughLink),
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "{} is a file, so no folder can be made there",
                    current.display()
                )))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => match std::fs::create_dir(&current) {
                Ok(()) => {}
                // Made meanwhile: check it again rather than trust it.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let meta = std::fs::symlink_metadata(&current)?;
                    if is_link(&meta) {
                        return Ok(Prepared::ThroughLink);
                    }
                }
                Err(e) => return Err(e),
            },
            Err(e) => return Err(e),
        }
    }
    Ok(Prepared::Ready)
}

/// Whether `path` exists as a link of any kind (it is then never written through).
pub(super) fn is_link_at(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| is_link(&m))
}

/// Whether `path` is an ordinary file with one name: not a link, junction or other
/// reparse point, and not hard-linked to another name. A library that writes a file
/// itself is checked with this afterwards.
pub(super) fn plain_file(path: &Path) -> io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    if is_link(&meta) || !meta.is_file() {
        return Ok(false);
    }
    Ok(link_count(path)? == 1)
}

/// How many names (hard links) the file at `path` has.
#[cfg(windows)]
fn link_count(path: &Path) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let file = std::fs::File::open(path)?;
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid value of plain integers.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the duration of the call and `info` is writable.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks)
}

#[cfg(unix)]
fn link_count(path: &Path) -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(u32::try_from(std::fs::symlink_metadata(path)?.nlink()).unwrap_or(u32::MAX))
}

/// A symlink, or on Windows any reparse point (junctions and mount points are not
/// reported as symlinks).
fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink() || is_reparse_point(meta)
}

#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    /// `FILE_ATTRIBUTE_REPARSE_POINT` from the Windows SDK.
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dot_names_name_the_root() {
        for name in ["./", ".", "", ".\\", "././"] {
            assert!(names_the_root(name), "{name:?}");
        }
        for name in ["/", "./a", "..", "\\"] {
            assert!(!names_the_root(name), "{name:?}");
        }
    }

    #[test]
    fn superscript_device_names_are_reserved() {
        assert!(is_reserved_device("COM\u{b9}"));
        assert!(is_reserved_device("lpt\u{b3}.txt"));
        assert!(!is_reserved_device("COM\u{b9}x"));
        assert!(!is_reserved_device("\u{b9}"));
    }

    #[cfg(windows)]
    #[test]
    fn plain_file_refuses_links_junctions_and_hard_links() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("file.bin");
        std::fs::write(&file, b"data").unwrap();
        assert!(plain_file(&file).unwrap(), "an ordinary file");

        let hard = tmp.path().join("hard.bin");
        std::fs::hard_link(&file, &hard).unwrap();
        assert!(!plain_file(&hard).unwrap(), "a second name of the same file");
        assert!(!plain_file(&file).unwrap(), "the first name of a hard-linked file");

        let dir = tmp.path().join("dir");
        std::fs::create_dir(&dir).unwrap();
        let junction = tmp.path().join("junction");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&dir).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(!plain_file(&junction).unwrap(), "a junction");

        // Symlinks need Developer Mode or elevation on Windows; without either the case
        // cannot be built here and is left out.
        let link = tmp.path().join("link.bin");
        match std::os::windows::fs::symlink_file(&file, &link) {
            Ok(()) => assert!(!plain_file(&link).unwrap(), "a symlink"),
            Err(e) => eprintln!("symlink case skipped: {e}"),
        }
    }

    #[test]
    fn prepare_dir_makes_nested_folders_and_refuses_a_file_in_the_way() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("out");
        let dir = root.join("a").join("b");
        assert_eq!(prepare_dir(&root, &dir).unwrap(), Prepared::Ready);
        assert!(dir.is_dir());
        std::fs::write(root.join("f"), b"x").unwrap();
        assert!(prepare_dir(&root, &root.join("f").join("g")).is_err());
    }
}
