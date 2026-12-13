//! What to do when the target file already exists, and the free name for "keep both".
//! The question itself is asked by the queue; this file holds the pieces.

use std::path::{Path, PathBuf};

use super::part_file::part_path_for;
use crate::constants::FIRST_COPY_NUMBER;

/// The user's answer when a download's target already exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExistsDecision {
    Overwrite,
    Skip,
    RenameTo(PathBuf),
}

/// `a.zip` -> `a (2).zip`, then `a (3).zip`, ... the first for which neither the file nor
/// its `.part` exists (a `.part` means another download is already using that name).
/// Only the last extension is kept apart: `a.tar.gz` -> `a.tar (2).gz`.
pub fn next_free_name(target: &Path) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = target.extension().map(|e| e.to_string_lossy().into_owned());
    (FIRST_COPY_NUMBER..)
        .map(|n| {
            let name = match &extension {
                Some(ext) => format!("{stem} ({n}).{ext}"),
                None => format!("{stem} ({n})"),
            };
            target.with_file_name(name)
        })
        .find(|candidate| !candidate.exists() && !part_path_for(candidate).exists())
        .expect("an unbounded range always yields a free name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_last_extension_only_and_handles_no_extension() {
        let dir = std::env::temp_dir().join(format!("ff-exists-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(next_free_name(&dir.join("a.tar.gz")), dir.join("a.tar (2).gz"));
        assert_eq!(next_free_name(&dir.join("README")), dir.join("README (2)"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
