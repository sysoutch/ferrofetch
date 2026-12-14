//! Which files form an archive, by file name only (nothing is opened): the volumes of one
//! archive are grouped, numbered, and only a set with every volume from the first to the
//! highest number present is returned.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{ArchiveKind, ArchiveSet};
use crate::transfer::sanitize_file_name;

/// `.partN.rar`: the multi-volume RAR naming of RAR 3 and later.
const RAR_PART_PREFIX: &str = "part";
/// Digits after `r` in the old RAR volume naming (`.r00`, `.r01` ...).
const OLD_RAR_DIGITS: std::ops::RangeInclusive<usize> = 2..=3;
/// Fewest digits of a numbered piece (`.001`).
const MIN_PIECE_DIGITS: usize = 3;
/// The number of the first `.partN.rar` and of the first numbered piece (`.001`).
const FIRST_NUMBER: u32 = 1;
/// In the old RAR naming `x.rar` comes first (number 0 here) and `x.r00` second.
const OLD_RAR_FIRST: u32 = 0;

/// How the volumes of one archive are named; volumes of different families never mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Family {
    /// `x.part1.rar`, `x.part2.rar` ...
    RarParts,
    /// `x.rar`, `x.r00`, `x.r01` ... (a lone `x.rar` is a one-volume set of this family).
    RarOld,
    /// `x.7z.001` ...
    SevenZPieces,
    /// `x.zip.001` ...
    ZipPieces,
    /// `x.ext.001` ...: any other file cut into pieces.
    Pieces,
    /// A one-file archive (`x.zip`, `x.7z`, `x.tar.gz`, `x.gz` ...).
    Single(KindKey),
}

/// `ArchiveKind` with an order, so families can key a sorted map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum KindKey {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    Gz,
    Bz2,
    Xz,
}

impl KindKey {
    fn kind(self) -> ArchiveKind {
        match self {
            KindKey::Zip => ArchiveKind::Zip,
            KindKey::SevenZ => ArchiveKind::SevenZ,
            KindKey::Tar => ArchiveKind::Tar,
            KindKey::TarGz => ArchiveKind::TarGz,
            KindKey::TarBz2 => ArchiveKind::TarBz2,
            KindKey::TarXz => ArchiveKind::TarXz,
            KindKey::Gz => ArchiveKind::Gz,
            KindKey::Bz2 => ArchiveKind::Bz2,
            KindKey::Xz => ArchiveKind::Xz,
        }
    }
}

impl Family {
    fn kind(self) -> ArchiveKind {
        match self {
            Family::RarParts | Family::RarOld => ArchiveKind::Rar,
            Family::SevenZPieces => ArchiveKind::SevenZ,
            Family::ZipPieces => ArchiveKind::Zip,
            Family::Pieces => ArchiveKind::Split,
            Family::Single(k) => k.kind(),
        }
    }

    fn first_number(self) -> u32 {
        match self {
            Family::RarOld => OLD_RAR_FIRST,
            _ => FIRST_NUMBER,
        }
    }
}

/// What a file name says about the archive it belongs to.
#[derive(Debug, PartialEq, Eq)]
struct Volume {
    family: Family,
    /// The name without the archive extensions and volume markers, letter case kept.
    stem: String,
    number: u32,
}

/// One set per archive, all volumes in `parts` (first included, in order), sorted by the
/// first volume's path. Incomplete sets (a missing first volume, a gap) are left out.
pub fn detect_archives(files: &[PathBuf]) -> Vec<ArchiveSet> {
    // (folder, family, stem without letter case) -> number -> path
    let mut groups: BTreeMap<(PathBuf, Family, String), BTreeMap<u32, PathBuf>> = BTreeMap::new();
    let mut singles = Vec::new();
    for path in files {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(volume) = parse(name) else { continue };
        if let Family::Single(k) = volume.family {
            singles.push(ArchiveSet { kind: k.kind(), first: path.clone(), parts: vec![path.clone()] });
            continue;
        }
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let key = (folder, volume.family, volume.stem.to_lowercase());
        // The same volume twice (`part1` and `part01`): the first one named wins.
        groups.entry(key).or_default().entry(volume.number).or_insert_with(|| path.clone());
    }
    let mut sets: Vec<ArchiveSet> = groups
        .into_iter()
        .filter_map(|((_, family, _), volumes)| complete(family, volumes))
        .chain(singles)
        .collect();
    sets.sort_by(|a, b| a.first.cmp(&b.first));
    sets
}

/// The set, if its volumes run from the family's first number to the highest without a gap.
fn complete(family: Family, volumes: BTreeMap<u32, PathBuf>) -> Option<ArchiveSet> {
    let first = family.first_number();
    let gapless = volumes.keys().zip(first..).all(|(&number, expected)| number == expected);
    if !gapless {
        return None;
    }
    let parts: Vec<PathBuf> = volumes.into_values().collect();
    Some(ArchiveSet { kind: family.kind(), first: parts.first()?.clone(), parts })
}

/// The archive's name without its archive extensions and volume markers: `x.part1.rar`,
/// `x.7z.001`, `x.tar.gz` give `x`; a piece `x.bin.001` and a compressed `x.txt.gz` give
/// the name of the file they hold (`x.bin`, `x.txt`). Used as the folder name when every
/// archive gets its own folder.
pub fn archive_stem(set: &ArchiveSet) -> String {
    let name = set.first.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    parse(&name).map(|v| v.stem).unwrap_or(name)
}

/// `archive_stem` made safe as one file or folder name (`..` and a trailing dot cannot
/// survive): the name a single compressed file or a joined split file is written as, and
/// the folder an archive unpacks into when each archive gets its own.
pub fn output_name(set: &ArchiveSet) -> String {
    sanitize_file_name(&archive_stem(set))
}

/// Reads one file name; `None` for anything that is not an archive or a volume of one.
fn parse(name: &str) -> Option<Volume> {
    let (stem, ext) = split_ext(name)?;
    let lower = ext.to_ascii_lowercase();
    let volume = |family, stem: &str, number| {
        (!stem.is_empty()).then(|| Volume { family, stem: stem.to_string(), number })
    };
    if lower == "rar" {
        // `x.part1.rar`; a plain `x.rar` is the first volume of the old naming.
        if let Some((inner, part)) = split_ext(stem) {
            let part = part.to_ascii_lowercase();
            if let Some(digits) = part.strip_prefix(RAR_PART_PREFIX).filter(|d| all_digits(d)) {
                return volume(Family::RarParts, inner, digits.parse().ok()?);
            }
        }
        return volume(Family::RarOld, stem, OLD_RAR_FIRST);
    }
    if let Some(digits) = lower.strip_prefix('r').filter(|d| OLD_RAR_DIGITS.contains(&d.len()) && all_digits(d)) {
        // `.r00` is the second volume.
        let n: u32 = digits.parse().ok()?;
        return volume(Family::RarOld, stem, n.checked_add(1)?);
    }
    if lower.len() >= MIN_PIECE_DIGITS && all_digits(&lower) {
        let number: u32 = lower.parse().ok()?;
        return match split_ext(stem) {
            Some((inner, inner_ext)) if inner_ext.eq_ignore_ascii_case("7z") => {
                volume(Family::SevenZPieces, inner, number)
            }
            Some((inner, inner_ext)) if inner_ext.eq_ignore_ascii_case("zip") => {
                volume(Family::ZipPieces, inner, number)
            }
            _ => volume(Family::Pieces, stem, number),
        };
    }
    let single = |k, stem: &str| volume(Family::Single(k), stem, FIRST_NUMBER);
    // `x.tar.gz` is a tar archive; `x.gz` alone one compressed file.
    let under_tar = |tar_kind, plain_kind| match split_ext(stem) {
        Some((inner, tar)) if tar.eq_ignore_ascii_case("tar") => single(tar_kind, inner),
        _ => single(plain_kind, stem),
    };
    match lower.as_str() {
        "zip" => single(KindKey::Zip, stem),
        "7z" => single(KindKey::SevenZ, stem),
        "tar" => single(KindKey::Tar, stem),
        "tgz" => single(KindKey::TarGz, stem),
        "tbz2" | "tbz" => single(KindKey::TarBz2, stem),
        "txz" => single(KindKey::TarXz, stem),
        "gz" => under_tar(KindKey::TarGz, KindKey::Gz),
        "bz2" => under_tar(KindKey::TarBz2, KindKey::Bz2),
        "xz" => under_tar(KindKey::TarXz, KindKey::Xz),
        _ => None,
    }
}

/// `(stem, extension)` at the last dot; a name starting with its only dot has no extension.
fn split_ext(name: &str) -> Option<(&str, &str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some((stem, ext))
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_are_not_archives_give_nothing() {
        for name in ["readme.txt", "x.part.rar.txt", ".zip", "x.r0", "x.r0000", "x.01", "noext"] {
            assert_eq!(parse(name), None, "{name}");
        }
    }

    #[test]
    fn volume_numbers() {
        assert_eq!(parse("a.part07.rar").unwrap().number, 7);
        assert_eq!(parse("a.rar").unwrap().number, OLD_RAR_FIRST);
        assert_eq!(parse("a.r00").unwrap().number, OLD_RAR_FIRST + 1);
        assert_eq!(parse("a.7z.012").unwrap().number, 12);
        // `x.partial.rar` is not a volume name; it is a one-volume old-style set.
        assert_eq!(parse("x.partial.rar").unwrap().family, Family::RarOld);
    }
}
