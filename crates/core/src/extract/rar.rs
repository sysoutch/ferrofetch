//! RAR archives through the UnRAR library (the `unrar` crate), single or in volumes
//! (`x.part1.rar` ..., `x.rar` + `x.r00` ...). The library reads the next volume itself.
//!
//! The library writes each entry itself; it is pointed at the runner's temporary file,
//! so the rename-when-complete rule holds here too. It cannot be interrupted inside an
//! entry, so a cancel takes effect when the current entry ends.
//!
//! In that mode UnRAR does no link or path checks of its own, so no entry may create
//! anything but a plain file holding its own data: redirections (symlinks, junctions,
//! hard links, file copies) are found by a listing pass first (`rar_redirects.rs`) and
//! refused, link attributes are refused too, and every written file is checked after
//! the library has written it (no link, no reparse point, one name only).

use std::path::Path;

use unrar::error::{Code, UnrarError, When};
use unrar::Archive;

use super::passwords::Probe;
use super::rar_redirects::{redirections, Pairing, Step};
use super::runner::{Runner, Target};
use super::safe_path::plain_file;
use super::{ArchiveSet, ExtractError};

/// `FILE_ATTRIBUTE_REPARSE_POINT`: a link stored by a Windows RAR.
const WINDOWS_REPARSE_POINT: u32 = 0x400;
/// `S_IFMT` and `S_IFLNK`: a link stored by a Unix RAR, whose attributes are the mode.
/// A Windows attribute set could in theory carry the same bits; such a file is then
/// refused as unsafe rather than risk writing a link.
const UNIX_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK: u32 = 0o120000;

// The UnRAR library reads a registry value (`GetRarDataPath`), but `unrar_sys` 0.5.8 does
// not link the Windows library those calls live in, so linking anything that uses RAR
// fails without this.
#[cfg(windows)]
#[link(name = "advapi32")]
unsafe extern "system" {}

fn archive<'a>(first: &'a Path, password: Option<&'a str>) -> Archive<'a> {
    match password {
        Some(pw) => Archive::with_password(first, pw),
        None => Archive::new(first),
    }
}

pub(super) fn probe(set: &ArchiveSet, password: Option<&str>) -> Result<Probe, ExtractError> {
    let Some(pw) = password else {
        let listing = match archive(&set.first, None).open_for_listing() {
            Ok(listing) => listing,
            // Encrypted headers: not even the names can be read.
            Err(e) if matches!(e.code, Code::MissingPassword | Code::BadPassword) => {
                return Ok(Probe::NeedsPassword)
            }
            Err(e) => return Err(map_error(&e, false, false)),
        };
        for entry in listing {
            let entry = entry.map_err(|e| map_error(&e, false, false))?;
            if entry.is_encrypted() {
                return Ok(Probe::NeedsPassword);
            }
        }
        return Ok(Probe::Fits);
    };
    // Any error with a password given means it does not open the archive.
    let Ok(mut cursor) = archive(&set.first, Some(pw)).open_for_processing() else {
        return Ok(Probe::NeedsPassword);
    };
    loop {
        let Ok(header) = cursor.read_header() else { return Ok(Probe::NeedsPassword) };
        let Some(header) = header else {
            // No encrypted file entry, and the (encrypted) headers read fine.
            return Ok(Probe::Fits);
        };
        let entry = header.entry();
        if entry.is_encrypted() && entry.is_file() {
            // Decodes the entry and checks its checksum, writing nothing.
            return Ok(if header.test().is_ok() { Probe::Fits } else { Probe::NeedsPassword });
        }
        cursor = match header.skip() {
            Ok(next) => next,
            Err(_) => return Ok(Probe::NeedsPassword),
        };
    }
}

pub(super) fn unpack(set: &ArchiveSet, password: Option<&str>, out: &mut Runner) -> Result<(), ExtractError> {
    let with_password = password.is_some();
    let listing = archive(&set.first, password)
        .open_for_listing()
        .map_err(|e| map_error(&e, false, with_password))?;
    let mut total = 0u64;
    for entry in listing {
        let entry = entry.map_err(|e| map_error(&e, false, with_password))?;
        if entry.is_file() {
            total += entry.unpacked_size;
        }
    }
    out.set_total(total);
    let listed = redirections(&set.first, password)?;
    let mut pairing = Pairing::new(&listed);
    let mut cursor = archive(&set.first, password)
        .open_for_processing()
        .map_err(|e| map_error(&e, false, with_password))?;
    loop {
        out.check_cancel()?;
        let Some(header) = cursor.read_header().map_err(|e| map_error(&e, false, with_password))? else {
            return Ok(());
        };
        let entry = header.entry();
        let name = entry.filename.to_string_lossy().into_owned();
        let (size, encrypted) = (entry.unpacked_size, entry.is_encrypted());
        let skip = |e: UnrarError| map_error(&e, encrypted, with_password);
        // The listing pass must describe this very entry, or its verdict is worthless.
        let redirect = match pairing.step(&name, entry.is_split_before())? {
            // What is left of an entry skipped in the previous volume: never extracted,
            // and its size was counted with the entry.
            Step::Continuation => {
                cursor = header.skip().map_err(skip)?;
                continue;
            }
            Step::Entry { redirect } => redirect,
        };
        if redirect {
            out.refuse(&name);
            cursor = header.skip().map_err(skip)?;
            out.advance(size);
            continue;
        }
        if entry.is_directory() {
            out.dir(&name)?;
            cursor = header.skip().map_err(skip)?;
            continue;
        }
        if is_link(entry.file_attr) {
            out.refuse(&name);
            cursor = header.skip().map_err(skip)?;
            out.advance(size);
            continue;
        }
        cursor = match out.target(&name)? {
            Target::Write(path) => {
                let (temp, file) = out.begin(&path)?;
                // The library opens the file itself and overwrites it.
                drop(file);
                let next = header.extract_to(&temp).map_err(skip)?;
                out.check_cancel()?;
                // Whatever the headers said: a link or a second name of another file
                // is not this entry's own data.
                if plain_file(&temp).unwrap_or(false) {
                    out.complete(&path)?;
                } else {
                    out.discard();
                    out.refuse(&name);
                }
                next
            }
            Target::Skip => header.skip().map_err(skip)?,
        };
        out.advance(size);
    }
}

fn is_link(attributes: u32) -> bool {
    attributes & WINDOWS_REPARSE_POINT != 0 || attributes & UNIX_TYPE_MASK == UNIX_SYMLINK
}

/// The library's error as ours. `encrypted`: the entry being read is encrypted;
/// `with_password`: a password was given (so a damaged-data error most likely means a
/// wrong one).
pub(super) fn map_error(e: &UnrarError, encrypted: bool, with_password: bool) -> ExtractError {
    match e.code {
        Code::MissingPassword => ExtractError::NeedsPassword,
        Code::BadPassword if with_password => ExtractError::WrongPassword,
        Code::BadPassword => ExtractError::NeedsPassword,
        Code::BadData if encrypted && with_password => ExtractError::WrongPassword,
        Code::ECreate | Code::EWrite | Code::EClose => ExtractError::Disk(e.to_string()),
        Code::EOpen if e.when == When::Process => {
            ExtractError::Corrupt("a volume of the archive is missing".into())
        }
        _ => ExtractError::Corrupt(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(code: Code, when: When) -> UnrarError {
        UnrarError::from(code, when)
    }

    #[test]
    fn library_errors_map_to_ours() {
        use ExtractError::*;
        assert_eq!(map_error(&err(Code::MissingPassword, When::Open), false, false), NeedsPassword);
        assert_eq!(map_error(&err(Code::BadPassword, When::Process), true, true), WrongPassword);
        assert_eq!(map_error(&err(Code::BadPassword, When::Open), false, false), NeedsPassword);
        assert_eq!(map_error(&err(Code::BadData, When::Process), true, true), WrongPassword);
        assert!(matches!(map_error(&err(Code::BadData, When::Process), false, false), Corrupt(_)));
        assert!(matches!(map_error(&err(Code::BadData, When::Process), true, false), Corrupt(_)));
        for code in [Code::ECreate, Code::EWrite, Code::EClose] {
            assert!(matches!(map_error(&err(code, When::Process), false, false), Disk(_)), "{code:?}");
        }
        assert_eq!(
            map_error(&err(Code::EOpen, When::Process), false, false),
            Corrupt("a volume of the archive is missing".into())
        );
        assert!(matches!(map_error(&err(Code::EOpen, When::Open), false, false), Corrupt(_)));
        assert!(matches!(map_error(&err(Code::UnknownFormat, When::Open), false, false), Corrupt(_)));
    }

    #[test]
    fn link_attributes() {
        assert!(is_link(WINDOWS_REPARSE_POINT));
        assert!(is_link(0o120777));
        assert!(!is_link(0o100644));
        // FILE_ATTRIBUTE_ARCHIVE, a plain Windows file.
        assert!(!is_link(0x20));
    }
}
