//! Single compressed files (`.gz`, `.bz2`, `.xz` that are not tar archives): unpacked to
//! the name without that extension. The decoders are shared with `tar.rs`.

use std::io::Read;

use super::detect::archive_stem;
use super::runner::{corrupt, Counted, Runner};
use super::split::Volumes;
use super::{ArchiveKind, ArchiveSet, ExtractError};

/// Which compression wraps the data.
#[derive(Clone, Copy)]
pub(super) enum Layer {
    None,
    Gz,
    Bz2,
    Xz,
}

/// `input` decompressed. Every decoder reads all concatenated streams, as the command-line
/// tools do.
pub(super) fn decoder<'a>(layer: Layer, input: impl Read + 'a) -> Box<dyn Read + 'a> {
    match layer {
        Layer::None => Box::new(input),
        Layer::Gz => Box::new(flate2::read::MultiGzDecoder::new(input)),
        Layer::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(input)),
        Layer::Xz => Box::new(xz2::read::XzDecoder::new_multi_decoder(input)),
    }
}

/// The archive's bytes as read from disk, counted for progress, with `layer` removed.
pub(super) fn open(set: &ArchiveSet, layer: Layer, out: &mut Runner) -> Result<Box<dyn Read>, ExtractError> {
    let volumes = Volumes::open(&set.parts)?;
    let total = volumes.len();
    let (counted, count) = Counted::new(volumes);
    out.follow_source(count, total);
    Ok(decoder(layer, counted))
}

pub(super) fn unpack(set: &ArchiveSet, out: &mut Runner) -> Result<(), ExtractError> {
    let layer = match set.kind {
        ArchiveKind::Gz => Layer::Gz,
        ArchiveKind::Bz2 => Layer::Bz2,
        _ => Layer::Xz,
    };
    let mut reader = open(set, layer, out)?;
    out.entry(&archive_stem(set), &mut reader, corrupt)
}
