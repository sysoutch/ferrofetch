//! Which links belong together: the package name a file name suggests (every volume of
//! a split archive gives the same one), and unique names inside one package.

use super::constants::{DEFAULT_PACKAGE_NAME, FIRST_COPY_NUMBER, MAX_EXTENSION_LEN};

/// Extensions of archives that are split into numbered volumes (`movie.7z.001`) or that
/// wrap another archive (`movie.tar.gz`); dropped together with the volume number.
const ARCHIVE_EXTENSIONS: &[&str] = &[
    "7z", "zip", "rar", "tar", "gz", "bz2", "xz", "zst", "lz", "cab", "arj",
];

/// Compression layers over a tar: `a.tar.gz` is the package `a`, not `a.tar`.
const TAR_LAYERS: &[&str] = &["gz", "bz2", "xz", "zst", "lz", "lzma", "z"];

/// `.partN.rar`: the multi-volume RAR naming of RAR 3 and later.
const PART_PREFIX: &str = "part";

/// Digits of a numbered split file (`.001`) and of an old RAR or split ZIP volume (`.r00`,
/// `.z01`).
const SPLIT_DIGITS: usize = 3;
const VOLUME_DIGITS: usize = 2;

/// Characters that separate words in file names but are not wanted in a package name.
const WORD_SEPARATORS: &[char] = &['.', '_'];

/// The package a file most likely belongs to: the name without its extension and without
/// the archive volume markers (`movie.part1.rar`, `movie.part02.rar`, `movie.r00`,
/// `movie.7z.001` and `movie.rar` all give `movie`); runs of `.` and `_` become a space.
/// Letter case is kept: grouping compares names without it.
pub fn package_name_for(file_name: &str) -> String {
    let name = file_name.trim();
    let stem = strip_volume(name).unwrap_or_else(|| strip_extension(name));
    let words = stem
        .split(|c| WORD_SEPARATORS.contains(&c))
        .filter(|w| !w.trim().is_empty())
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        DEFAULT_PACKAGE_NAME.to_string()
    } else {
        words
    }
}

/// Whether two packages are the same group: names equal ignoring letter case, the same
/// folder.
pub fn same_package(name_a: &str, save_to_a: &str, name_b: &str, save_to_b: &str) -> bool {
    save_to_a == save_to_b && name_a.to_lowercase() == name_b.to_lowercase()
}

/// `name`, or the first of `a (2).zip`, `a (3).zip` ... that `taken` does not report.
/// Only the last extension is kept apart (`a.tar.gz` -> `a.tar (2).gz`), as for files.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (FIRST_COPY_NUMBER..)
        .map(|n| numbered_name(name, n))
        .find(|candidate| !taken(candidate))
        .expect("an unbounded range always yields a free name")
}

/// `name` as its `n`-th copy: `a (n).zip`.
pub fn numbered_name(name: &str, n: u32) -> String {
    match split_extension(name) {
        (stem, Some(ext)) => format!("{stem} ({n}).{ext}"),
        (stem, None) => format!("{stem} ({n})"),
    }
}

/// `(stem, Some(ext))` for a name with an extension; a leading dot alone is not one.
fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && is_extension(ext) => (stem, Some(ext)),
        _ => (name, None),
    }
}

/// Short and without spaces: "v1.2 final" has no extension "2 final".
fn is_extension(ext: &str) -> bool {
    !ext.is_empty() && ext.len() <= MAX_EXTENSION_LEN && ext.chars().all(|c| c.is_alphanumeric())
}

/// The name without its extension; `a.tar.gz` without both layers.
fn strip_extension(name: &str) -> &str {
    let (stem, ext) = split_extension(name);
    let Some(ext) = ext else { return name };
    if TAR_LAYERS.iter().any(|l| l.eq_ignore_ascii_case(ext)) {
        if let (inner, Some(tar)) = split_extension(stem) {
            if tar.eq_ignore_ascii_case("tar") {
                return inner;
            }
        }
    }
    stem
}

/// The stem of a volume of a split archive, `None` for any other name.
fn strip_volume(name: &str) -> Option<&str> {
    let (stem, ext) = split_extension(name);
    let ext = ext?.to_ascii_lowercase();
    if ext == "rar" {
        // `movie.part1.rar`; a plain `movie.rar` is handled as an ordinary extension.
        let (inner, part) = split_extension(stem);
        let digits = part?.to_ascii_lowercase();
        let digits = digits.strip_prefix(PART_PREFIX)?;
        return (!digits.is_empty() && all_digits(digits)).then_some(inner);
    }
    if ext.len() == SPLIT_DIGITS && all_digits(&ext) {
        // `movie.7z.001`: the archive's own extension goes too.
        return Some(match split_extension(stem) {
            (inner, Some(archive))
                if ARCHIVE_EXTENSIONS
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(archive)) =>
            {
                inner
            }
            _ => stem,
        });
    }
    let volume = ext.strip_prefix('r').or_else(|| ext.strip_prefix('z'))?;
    (volume.len() == VOLUME_DIGITS && all_digits(volume)).then_some(stem)
}

fn all_digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_of_one_archive_share_a_name() {
        for n in [
            "movie.part1.rar",
            "movie.PART02.rar",
            "movie.r00",
            "movie.z01",
            "movie.7z.001",
            "movie.001",
            "movie.zip",
            "movie.rar",
        ] {
            assert_eq!(package_name_for(n), "movie", "{n}");
        }
        assert_eq!(package_name_for("Movie.rar"), "Movie");
        assert_eq!(package_name_for("backup.tar.gz"), "backup");
    }

    #[test]
    fn separators_become_spaces() {
        assert_eq!(
            package_name_for("My.Holiday__2024.part3.rar"),
            "My Holiday 2024"
        );
        assert_eq!(package_name_for("debian-13.iso"), "debian-13");
        // Nothing left: the default name.
        assert_eq!(package_name_for("..."), DEFAULT_PACKAGE_NAME);
        // No extension: the whole name.
        assert_eq!(package_name_for("README"), "README");
        // Not volumes: `.part` without digits, `.r0` with too few.
        assert_eq!(package_name_for("x.partial.rar"), "x partial");
        assert_eq!(package_name_for("x.r0"), "x");
    }

    #[test]
    fn unique_names_count_up() {
        let taken = ["a.zip", "a (2).zip"];
        let is_taken = |n: &str| taken.contains(&n);
        assert_eq!(unique_name("b.zip", is_taken), "b.zip");
        assert_eq!(unique_name("a.zip", is_taken), "a (3).zip");
        assert_eq!(unique_name("a.tar.gz", |n| n == "a.tar.gz"), "a.tar (2).gz");
        assert_eq!(unique_name("README", |n| n == "README"), "README (2)");
    }

    #[test]
    fn same_package_ignores_case_of_the_name_only() {
        assert!(same_package("Movie", "D:/x", "movie", "D:/x"));
        assert!(!same_package("Movie", "D:/x", "movie", "D:/y"));
    }
}
