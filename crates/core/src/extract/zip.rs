//! Zip archives, also when cut into numbered pieces (`x.zip.001` ...), with AES or the
//! legacy ZipCrypto encryption.

use std::io::Read;

use tokio_util::sync::CancellationToken;
use zip::result::ZipError;
use zip::ZipArchive;

use super::passwords::{decodes, Probe};
use super::runner::{corrupt, Runner, Target};
use super::split::Volumes;
use super::{ArchiveSet, ExtractError};

fn open(set: &ArchiveSet) -> Result<ZipArchive<Volumes>, ExtractError> {
    ZipArchive::new(Volumes::open(&set.parts)?).map_err(corrupt)
}

/// What the central directory says about one entry, read before its data.
struct Meta {
    name: String,
    size: u64,
    is_dir: bool,
    is_symlink: bool,
    encrypted: bool,
}

fn meta(archive: &ZipArchive<Volumes>, index: usize) -> Result<Meta, ExtractError> {
    let e = archive.by_index_data(index).map_err(corrupt)?;
    let name = match e.name() {
        Ok(n) => n.into_owned(),
        Err(_) => String::from_utf8_lossy(e.name_raw()).into_owned(),
    };
    // Some Windows tools end folder names with a backslash, which the crate does not see.
    let is_dir = e.is_dir() || name.ends_with('\\');
    Ok(Meta { name, size: e.size(), is_dir, is_symlink: e.is_symlink(), encrypted: e.encrypted() })
}

pub(super) fn probe(set: &ArchiveSet, password: Option<&str>, cancel: &CancellationToken) -> Result<Probe, ExtractError> {
    let mut archive = open(set)?;
    // The smallest encrypted file: the cheapest full decode that proves a password.
    let mut smallest: Option<(u64, usize)> = None;
    for i in 0..archive.len() {
        let m = meta(&archive, i)?;
        if m.encrypted && !m.is_dir && smallest.is_none_or(|(size, _)| m.size < size) {
            smallest = Some((m.size, i));
        }
    }
    let Some((_, index)) = smallest else { return Ok(Probe::Fits) };
    let Some(password) = password else { return Ok(Probe::NeedsPassword) };
    let fits = match archive.by_index_decrypt(index, password.as_bytes()) {
        // ZipCrypto's header check passes about one wrong password in 256; the checksum
        // at the end of the decode catches it.
        Ok(mut file) => decodes(&mut file, cancel)?,
        Err(_) => false,
    };
    Ok(if fits { Probe::Fits } else { Probe::NeedsPassword })
}

pub(super) fn unpack(set: &ArchiveSet, password: Option<&str>, out: &mut Runner) -> Result<(), ExtractError> {
    let mut archive = open(set)?;
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        entries.push(meta(&archive, i)?);
    }
    out.set_total(entries.iter().filter(|m| !m.is_dir).map(|m| m.size).sum());
    for (index, m) in entries.iter().enumerate() {
        out.check_cancel()?;
        if m.is_dir {
            out.dir(&m.name)?;
            continue;
        }
        if m.is_symlink {
            out.refuse(&m.name);
            out.advance(m.size);
            continue;
        }
        let Target::Write(path) = out.target(&m.name)? else {
            out.advance(m.size);
            continue;
        };
        let mut file = if m.encrypted {
            let password = password.ok_or(ExtractError::NeedsPassword)?;
            archive.by_index_decrypt(index, password.as_bytes()).map_err(|e| match e {
                ZipError::InvalidPassword => ExtractError::WrongPassword,
                e => corrupt(e),
            })?
        } else {
            archive.by_index(index).map_err(corrupt)?
        };
        out.write(&path, &mut file as &mut dyn Read, corrupt)?;
    }
    Ok(())
}
