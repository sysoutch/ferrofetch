//! Tar archives, plain or compressed (`.tar.gz`/`.tgz`, `.tar.bz2`/`.tbz2`, `.tar.xz`/
//! `.txz`). Read front to back as a stream; links and device entries are never created.

use tar::EntryType;

use super::compressed::{self, Layer};
use super::runner::{corrupt, Runner};
use super::{ArchiveKind, ArchiveSet, ExtractError};

pub(super) fn unpack(set: &ArchiveSet, out: &mut Runner) -> Result<(), ExtractError> {
    let layer = match set.kind {
        ArchiveKind::TarGz => Layer::Gz,
        ArchiveKind::TarBz2 => Layer::Bz2,
        ArchiveKind::TarXz => Layer::Xz,
        _ => Layer::None,
    };
    let reader = compressed::open(set, layer, out)?;
    let mut archive = tar::Archive::new(reader);
    for entry in archive.entries().map_err(corrupt)? {
        out.check_cancel()?;
        let mut entry = entry.map_err(corrupt)?;
        // The raw stored name: `path()` would already interpret it.
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        match entry.header().entry_type() {
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                out.entry(&name, &mut entry, corrupt)?
            }
            EntryType::Directory => out.dir(&name)?,
            // A link could point anywhere, and a later entry could write through it.
            EntryType::Symlink | EntryType::Link => out.refuse(&name),
            // Devices, pipes and metadata records hold no file to unpack.
            _ => {}
        }
    }
    Ok(())
}
