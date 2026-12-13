//! `<target>.part.state`: which bytes of the `.part` file are really there.
//! The `.part` is pre-allocated to full size, so its length says nothing; this file does.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::part_file::part_path_for;
use super::plan::{covers_exactly, ChunkRange};
use crate::constants::{STATE_SUFFIX, STATE_TMP_SUFFIX};

/// What a later run needs to continue, and to notice the remote file changed meanwhile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferState {
    pub url: String,
    pub total: Option<u64>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub chunks: Vec<ChunkRange>,
}

impl TransferState {
    /// Bytes already on disk according to this state.
    pub fn done(&self) -> u64 {
        self.chunks.iter().map(|c| c.done).sum()
    }
}

/// `dir/name.zip` -> `dir/name.zip.part.state`.
pub fn state_path_for(target: &Path) -> PathBuf {
    let mut name = part_path_for(target).into_os_string();
    name.push(STATE_SUFFIX);
    PathBuf::from(name)
}

fn tmp_path_for(target: &Path) -> PathBuf {
    let mut name = state_path_for(target).into_os_string();
    name.push(STATE_TMP_SUFFIX);
    PathBuf::from(name)
}

/// Reads the state for `target`. Anything missing, unreadable, garbled or internally
/// inconsistent is `None`: starting over is always safe, trusting a bad file is not.
pub fn load(target: &Path) -> Option<TransferState> {
    let bytes = std::fs::read(state_path_for(target)).ok()?;
    let state: TransferState = serde_json::from_slice(&bytes).ok()?;
    let total = state.total?;
    covers_exactly(&state.chunks, total).then_some(state)
}

/// Replaces the state file atomically: write a temp file, flush it, rename it over.
pub fn save(target: &Path, state: &TransferState) -> io::Result<()> {
    let tmp = tmp_path_for(target);
    let json = serde_json::to_vec(state).map_err(io::Error::other)?;
    let mut file = File::create(&tmp)?;
    file.write_all(&json)?;
    // Without this a power cut could leave the rename durable but the contents not.
    file.sync_all()?;
    drop(file); // Windows cannot rename an open file.
    std::fs::rename(&tmp, state_path_for(target))
}

/// Deletes the state file; a missing file is fine. Any other failure (a sharing violation
/// from antivirus or the indexer, say) is returned with the path: a stale state left next
/// to a `.part` that gets rewritten would later "resume" over the wrong bytes, so callers
/// must stop before touching the `.part`.
pub fn remove(target: &Path) -> io::Result<()> {
    let path = state_path_for(target);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(io::Error::new(e.kind(), format!("cannot remove {}: {e}", path.display())))
        }
    }
    // The temp file is never read back, so a leftover one is harmless.
    let _ = std::fs::remove_file(tmp_path_for(target));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::plan::plan_chunks;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ff-state-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample() -> TransferState {
        let mut chunks = plan_chunks(3 << 20, 3).chunks;
        chunks[1].done = 1234;
        TransferState {
            url: "http://h/f.bin".into(),
            total: Some(3 << 20),
            etag: Some("\"e\"".into()),
            last_modified: None,
            chunks,
        }
    }

    #[test]
    fn round_trips_and_replaces() {
        let target = dir("rt").join("f.bin");
        assert_eq!(state_path_for(&target).file_name().unwrap(), "f.bin.part.state");
        assert_eq!(load(&target), None);

        let mut state = sample();
        save(&target, &state).unwrap();
        assert_eq!(load(&target), Some(state.clone()));
        assert_eq!(load(&target).unwrap().done(), 1234);

        state.chunks[0].done = 99;
        save(&target, &state).unwrap();
        assert_eq!(load(&target), Some(state));
        assert!(!tmp_path_for(&target).exists());

        remove(&target).unwrap();
        assert!(!state_path_for(&target).exists());
        remove(&target).unwrap(); // a missing file is fine
    }

    #[test]
    fn removal_failure_is_reported_with_path() {
        let target = dir("stuck").join("f.bin");
        // A non-empty folder at the state path cannot be removed as a file.
        let state = state_path_for(&target);
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("keep"), b"x").unwrap();
        let err = remove(&target).unwrap_err();
        assert!(err.to_string().contains("f.bin.part.state"), "{err}");
    }

    #[test]
    fn rejects_bad_files() {
        let target = dir("bad").join("f.bin");
        std::fs::write(state_path_for(&target), b"{ not json").unwrap();
        assert_eq!(load(&target), None);

        let mut no_total = sample();
        no_total.total = None;
        save(&target, &no_total).unwrap();
        assert_eq!(load(&target), None);

        let mut overclaimed = sample();
        overclaimed.chunks[2].done = overclaimed.chunks[2].size() + 1;
        save(&target, &overclaimed).unwrap();
        assert_eq!(load(&target), None);
    }
}
