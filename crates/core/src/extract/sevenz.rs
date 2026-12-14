//! 7z archives, also in numbered volumes (`x.7z.001` ...), with AES encryption of the
//! data and of the header.

use std::collections::HashSet;

use sevenz_rust2::{ArchiveReader, EntryDecision, Error, Password};
use tokio_util::sync::CancellationToken;

use super::passwords::{decodes, Probe};
use super::runner::{corrupt, Runner, Target};
use super::split::Volumes;
use super::{ArchiveSet, ExtractError};
use crate::constants::SEVENZ_MEMORY_LIMIT_KB;

/// `FILE_ATTRIBUTE_REPARSE_POINT`: a Windows symlink or junction stored in the archive.
const WINDOWS_REPARSE_POINT: u32 = 0x400;
/// 7-Zip keeps a Unix mode in the high 16 bits of the attributes when this bit is set.
const UNIX_EXTENSION: u32 = 0x8000;
const UNIX_MODE_SHIFT: u32 = 16;
/// `S_IFMT` and `S_IFLNK` of a Unix mode.
const UNIX_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK: u32 = 0o120000;

fn open(set: &ArchiveSet, password: Option<&str>) -> Result<ArchiveReader<Volumes>, Error> {
    let volumes = Volumes::open(&set.parts).map_err(|e| Error::Other(e.to_string().into()))?;
    let password = password.map(Password::from).unwrap_or_else(Password::empty);
    ArchiveReader::new_with_memory_limit(volumes, password, SEVENZ_MEMORY_LIMIT_KB)
}

/// Names of the entries whose data is encrypted.
fn encrypted_names(reader: &ArchiveReader<Volumes>) -> HashSet<String> {
    let archive = reader.archive();
    (0..archive.files.len())
        .filter(|&i| archive.is_file_encrypted(i))
        .map(|i| archive.files[i].name.clone())
        .collect()
}

pub(super) fn probe(set: &ArchiveSet, password: Option<&str>, cancel: &CancellationToken) -> Result<Probe, ExtractError> {
    let Some(pw) = password else {
        return match open(set, None) {
            // An encrypted header: nothing can be read without the password.
            Err(Error::PasswordRequired) => Ok(Probe::NeedsPassword),
            Err(e) => Err(map_error(e)),
            Ok(reader) if encrypted_names(&reader).is_empty() => Ok(Probe::Fits),
            Ok(_) => Ok(Probe::NeedsPassword),
        };
    };
    // A wrong password garbles an encrypted header, whatever error that then gives.
    let Ok(mut reader) = open(set, Some(pw)) else { return Ok(Probe::NeedsPassword) };
    let encrypted = encrypted_names(&reader);
    if encrypted.is_empty() {
        return Ok(Probe::Fits);
    }
    // Decode the first encrypted entry in full; `Continue` has its checksum verified.
    let mut verdict: Option<Result<bool, ExtractError>> = None;
    let walked = reader.for_each_entries_with_decision(|entry, data| {
        if verdict.is_some() {
            return Ok(EntryDecision::Stop);
        }
        if entry.has_stream && encrypted.contains(&entry.name) {
            verdict = Some(decodes(data, cancel));
        }
        Ok(EntryDecision::Continue)
    });
    match (verdict, walked) {
        (Some(Err(e)), _) => Err(e),
        (Some(Ok(true)), Ok(())) => Ok(Probe::Fits),
        _ => Ok(Probe::NeedsPassword),
    }
}

pub(super) fn unpack(set: &ArchiveSet, password: Option<&str>, out: &mut Runner) -> Result<(), ExtractError> {
    let mut reader = open(set, password).map_err(map_error)?;
    let total = reader.archive().files.iter().filter(|f| !f.is_directory).map(|f| f.size).sum();
    out.set_total(total);
    // The callback can only hand back the crate's error, so ours waits here.
    let mut failure: Option<ExtractError> = None;
    let walked = reader.for_each_entries(|entry, data| {
        let step = (|| {
            out.check_cancel()?;
            if entry.is_anti_item {
                return Ok(());
            }
            if entry.is_directory {
                return out.dir(&entry.name);
            }
            if is_link(entry.has_windows_attributes, entry.windows_attributes) {
                out.refuse(&entry.name);
                out.advance(entry.size);
                return Ok(());
            }
            match out.target(&entry.name)? {
                Target::Write(path) => out.write(&path, data, corrupt),
                // The reader decodes what is left unread, as a solid archive needs.
                Target::Skip => {
                    out.advance(entry.size);
                    Ok(())
                }
            }
        })();
        match step {
            Ok(()) => Ok(true),
            Err(e) => {
                failure = Some(e);
                Err(Error::Other("stopped".into()))
            }
        }
    });
    match (failure, walked) {
        (Some(e), _) => Err(e),
        (None, Err(e)) => Err(map_error(e)),
        (None, Ok(())) => Ok(()),
    }
}

/// A symlink or junction, stored as a Windows reparse point or as a Unix mode.
fn is_link(has_attributes: bool, attributes: u32) -> bool {
    if !has_attributes {
        return false;
    }
    let unix_link = attributes & UNIX_EXTENSION != 0
        && (attributes >> UNIX_MODE_SHIFT) & UNIX_TYPE_MASK == UNIX_SYMLINK;
    attributes & WINDOWS_REPARSE_POINT != 0 || unix_link
}

fn map_error(e: Error) -> ExtractError {
    match e {
        Error::PasswordRequired => ExtractError::NeedsPassword,
        Error::MaybeBadPassword(_) => ExtractError::WrongPassword,
        e => corrupt(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_recognised_from_either_attribute_kind() {
        assert!(is_link(true, WINDOWS_REPARSE_POINT));
        assert!(is_link(true, UNIX_EXTENSION | (UNIX_SYMLINK << UNIX_MODE_SHIFT)));
        let regular_unix = UNIX_EXTENSION | (0o100644 << UNIX_MODE_SHIFT);
        assert!(!is_link(true, regular_unix));
        assert!(!is_link(false, WINDOWS_REPARSE_POINT));
    }
}
