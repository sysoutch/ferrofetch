//! Which entries of a RAR archive are redirections: Unix or Windows symlinks, junctions,
//! hard links and file copies. In the mode the `unrar` crate extracts with (a named
//! destination file), UnRAR turns off its own path and link checks and would create such
//! an entry as a link to, or a copy of, a file chosen by the archive. The crate does not
//! pass the header's redirection type on, so it is read here with the library's own
//! header call (`RARReadHeaderEx`, from `unrar_sys`), in a listing pass of the same
//! archive with the same password.
//!
//! UnRAR sets the redirection type for every kind of link it acts on: RAR 5 redirection
//! records, and RAR 4 Unix symlinks (recognised by their attributes when the header is
//! read). An entry whose type is anything but "none" is refused.

use std::ffi::CString;
use std::path::Path;
use std::ptr;

use unrar::error::{Code, UnrarError, When};
use unrar_sys as native;

use super::ExtractError;

/// `FSREDIR_NONE` in UnRAR's `headers.hpp`.
const NO_REDIRECTION: u32 = 0;

/// One entry, in archive order.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Listed {
    pub name: String,
    pub redirect: bool,
}

/// What the extraction pass does with one header it reads.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// The rest of the entry before it, continued from the previous volume. Extract mode
    /// shows it after an entry that spans volumes was skipped; list mode never does. It
    /// is skipped, never extracted.
    Continuation,
    /// The next entry of the listing.
    Entry { redirect: bool },
}

/// Pairs the headers of the extraction pass with the entries of the listing pass.
pub(super) struct Pairing<'a> {
    listed: &'a [Listed],
    next: usize,
}

impl<'a> Pairing<'a> {
    pub fn new(listed: &'a [Listed]) -> Pairing<'a> {
        Pairing { listed, next: 0 }
    }

    /// The verdict for the header `name`; `continuation` is its split-before flag. Fails
    /// closed: a header the listing does not describe at this point (another name, past
    /// its end, or a continuation of anything but the entry just paired) ends the
    /// extraction as damaged, so a verdict is never applied to the wrong entry.
    pub fn step(&mut self, name: &str, continuation: bool) -> Result<Step, ExtractError> {
        let mismatch = || ExtractError::Corrupt("the archive lists different entries when read again".into());
        if continuation {
            let previous = self.next.checked_sub(1).and_then(|i| self.listed.get(i));
            return match previous {
                Some(entry) if entry.name == name => Ok(Step::Continuation),
                _ => Err(mismatch()),
            };
        }
        let entry = self.listed.get(self.next).filter(|e| e.name == name).ok_or_else(mismatch)?;
        self.next += 1;
        Ok(Step::Entry { redirect: entry.redirect })
    }
}

fn is_redirect(redir_type: u32) -> bool {
    redir_type != NO_REDIRECTION
}

/// Closes the archive handle however the listing ends.
struct Handle(*const native::Handle);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful RAROpenArchiveEx and is closed once.
        unsafe { native::RARCloseArchive(self.0) };
    }
}

/// Every entry of the archive whose first volume is `first`, in order, each with whether
/// it is a redirection. Every volume is read, as in extraction.
pub(super) fn redirections(first: &Path, password: Option<&str>) -> Result<Vec<Listed>, ExtractError> {
    let name = archive_name(first)?;
    let mut data = native::OpenArchiveDataEx::new(name.as_ptr(), native::RAR_OM_LIST);
    // SAFETY: `data` and the name it points to live until the call returns. The binding
    // takes a const pointer, but the library writes `open_result` through it, so the
    // pointer is made from a mutable borrow.
    let raw = unsafe { native::RAROpenArchiveEx(ptr::addr_of_mut!(data).cast_const()) };
    if raw.is_null() || data.open_result != 0 {
        if !raw.is_null() {
            drop(Handle(raw));
        }
        return Err(error(data.open_result as i32, When::Open, password.is_some()));
    }
    let handle = Handle(raw);
    // Kept alive until the handle is closed: UnRAR may read it while listing.
    let password = password
        .map(|p| CString::new(p).map_err(|_| ExtractError::Corrupt("the password holds a zero byte".into())))
        .transpose()?;
    if let Some(pw) = &password {
        // SAFETY: the handle is open and the password is a valid C string.
        unsafe { native::RARSetPassword(handle.0, pw.as_ptr()) };
    }
    // Large (about 10 KiB), so it lives on the heap.
    let mut header = Box::new(native::HeaderDataEx::default());
    let mut out = Vec::new();
    loop {
        // SAFETY: the handle is open and `header` is a writable HeaderDataEx (made from a
        // mutable borrow: the library fills it through the binding's const pointer).
        let code = unsafe { native::RARReadHeaderEx(handle.0, ptr::from_mut(&mut *header).cast_const()) };
        if code == native::ERAR_END_ARCHIVE {
            return Ok(out);
        }
        if code != native::ERAR_SUCCESS {
            return Err(error(code, When::Read, password.is_some()));
        }
        out.push(Listed { name: name_of(&header.filename_w), redirect: is_redirect(header.redir_type) });
        // SAFETY: the handle is open; skipping takes no buffers.
        let code = unsafe { native::RARProcessFileW(handle.0, native::RAR_SKIP, ptr::null(), ptr::null()) };
        if code != native::ERAR_SUCCESS {
            return Err(error(code, When::Process, password.is_some()));
        }
    }
}

fn error(code: i32, when: When, with_password: bool) -> ExtractError {
    match Code::from(code) {
        Some(code) => super::rar::map_error(&UnrarError::from(code, when), false, with_password),
        None => ExtractError::Corrupt(format!("the RAR library failed with code {code}")),
    }
}

/// The archive path in the form the binding takes on this platform: a C string on Linux
/// and NetBSD, where UnRAR opens archives by their byte name, a wide string elsewhere.
#[cfg(any(target_os = "linux", target_os = "netbsd"))]
fn archive_name(path: &Path) -> Result<CString, ExtractError> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| ExtractError::Corrupt("the archive path holds a zero byte".into()))
}

#[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
fn archive_name(path: &Path) -> Result<Vec<native::WCHAR>, ExtractError> {
    Ok(wide(path))
}

/// The path as the nul-terminated wide string the library takes.
#[cfg(windows)]
fn wide(path: &Path) -> Vec<native::WCHAR> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "netbsd")))]
fn wide(path: &Path) -> Vec<native::WCHAR> {
    path.to_string_lossy().chars().map(|c| c as native::WCHAR).chain(std::iter::once(0)).collect()
}

/// The entry name from the header's nul-terminated wide buffer, as the `unrar` crate
/// reads it, so the two passes can be matched by name.
#[cfg(windows)]
fn name_of(buf: &[native::WCHAR]) -> String {
    // `WCHAR` is UTF-16 on Windows.
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(not(windows))]
fn name_of(buf: &[native::WCHAR]) -> String {
    buf.iter().take_while(|&&c| c != 0).filter_map(|&c| char::from_u32(c as u32)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
    }

    #[test]
    fn every_redirection_type_is_a_redirection() {
        assert!(!is_redirect(0), "a plain file");
        // Unix symlink, Windows symlink, junction, hard link, file copy: every kind
        // UnRAR knows, and any it may learn later.
        for t in 1..=6 {
            assert!(is_redirect(t), "{t}");
        }
    }

    #[test]
    fn lists_the_entries_of_real_archives_in_order() {
        let plain = redirections(&fixture("unrar-crate-version.rar"), None).unwrap();
        assert_eq!(plain, vec![Listed { name: "VERSION".into(), redirect: false }]);
        let crypted = redirections(&fixture("unrar-crate-crypted.rar"), Some("unrar")).unwrap();
        assert_eq!(crypted, vec![Listed { name: ".gitignore".into(), redirect: false }]);
    }

    fn listing(entries: &[(&str, bool)]) -> Vec<Listed> {
        entries.iter().map(|(n, r)| Listed { name: n.to_string(), redirect: *r }).collect()
    }

    fn corrupt(r: Result<Step, ExtractError>) -> bool {
        matches!(r, Err(ExtractError::Corrupt(_)))
    }

    #[test]
    fn a_skipped_entry_that_continues_in_the_next_volume_is_followed_by_its_continuation() {
        let listed = listing(&[("big.bin", false), ("after.txt", false)]);
        let mut p = Pairing::new(&listed);
        assert_eq!(p.step("big.bin", false), Ok(Step::Entry { redirect: false }));
        assert_eq!(p.step("big.bin", true), Ok(Step::Continuation));
        assert_eq!(p.step("after.txt", false), Ok(Step::Entry { redirect: false }));
    }

    #[test]
    fn several_continuations_in_a_row_belong_to_one_entry() {
        let listed = listing(&[("huge.bin", true), ("x.txt", false)]);
        let mut p = Pairing::new(&listed);
        assert_eq!(p.step("huge.bin", false), Ok(Step::Entry { redirect: true }));
        for _ in 0..3 {
            assert_eq!(p.step("huge.bin", true), Ok(Step::Continuation));
        }
        assert_eq!(p.step("x.txt", false), Ok(Step::Entry { redirect: false }));
    }

    #[test]
    fn a_continuation_of_another_name_fails_closed() {
        let listed = listing(&[("a.bin", false), ("b.bin", false)]);
        let mut p = Pairing::new(&listed);
        p.step("a.bin", false).unwrap();
        assert!(corrupt(p.step("b.bin", true)));
        // Nor can a continuation come first.
        let mut p = Pairing::new(&listed);
        assert!(corrupt(p.step("a.bin", true)));
    }

    #[test]
    fn a_listing_that_ends_early_fails_closed() {
        let listed = listing(&[("a.bin", false)]);
        let mut p = Pairing::new(&listed);
        p.step("a.bin", false).unwrap();
        assert!(corrupt(p.step("b.bin", false)));
    }

    #[test]
    fn a_different_name_fails_closed() {
        let listed = listing(&[("a.bin", false), ("b.bin", true)]);
        let mut p = Pairing::new(&listed);
        p.step("a.bin", false).unwrap();
        // The extraction pass sees another entry where the listing had the redirection.
        assert!(corrupt(p.step("c.bin", false)));
    }

    #[test]
    fn a_missing_archive_is_an_error() {
        assert!(redirections(&fixture("no-such.rar"), None).is_err());
    }
}
