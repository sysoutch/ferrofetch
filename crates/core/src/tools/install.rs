//! Downloading the tool into the tools folder: only a file whose SHA-256 is the one the
//! release publishes is ever kept, and it reaches its final name in one rename.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use ferrofetch_shared::ToolInstall;
use sha2::{Digest, Sha256};

use super::{ReleaseFetch, DOWNLOAD_SUFFIX, SUMS_MAX_BYTES, TOOL_MAX_BYTES, TOOL_SUMS_FILE};

/// How much of the installed file is hashed at a time.
const HASH_BUFFER: usize = 64 * 1024;
/// Owner may write; everyone may read and run, as an installed program is.
#[cfg(unix)]
const EXECUTABLE_MODE: u32 = 0o755;

const MISMATCH: &str = "The downloaded file does not match its published checksum; it was not kept.";

/// Fetches the release's checksum list from `base_url`, then the release file
/// `file_name` unless `tools_dir` holds it already with that sum, and puts the checked
/// file at `tools_dir/file_name`. The file is never started here.
pub async fn install_tool(
    fetch: &dyn ReleaseFetch,
    base_url: &str,
    file_name: &str,
    tools_dir: &Path,
) -> Result<ToolInstall, String> {
    if !is_plain_name(file_name) {
        return Err(format!("Not a file name: {file_name}"));
    }
    let sums = fetch.fetch(&format!("{base_url}{TOOL_SUMS_FILE}"), SUMS_MAX_BYTES).await?;
    let expected = super::sum_for(&String::from_utf8_lossy(&sums), file_name)
        .ok_or_else(|| format!("The release lists no checksum for {file_name}."))?;
    let target = tools_dir.join(file_name);
    let path = target.display().to_string();

    let existing = target.clone();
    if blocking(move || hash_file(&existing)).await? == Some(expected.clone()) {
        return Ok(ToolInstall { path, updated: false });
    }

    let bytes = fetch.fetch(&format!("{base_url}{file_name}"), TOOL_MAX_BYTES).await?;
    let dir = tools_dir.to_path_buf();
    blocking(move || {
        // Checked before anything touches the disk, so a wrong file leaves no trace.
        if hex::encode(Sha256::digest(&bytes)) != expected {
            return Err(MISMATCH.to_string());
        }
        put_in_place(&dir, &target, &bytes)
    })
    .await??;
    Ok(ToolInstall { path, updated: true })
}

/// Writes `bytes` next to `target` under a temporary name and renames it over `target`;
/// whatever fails, the temporary file does not stay behind.
fn put_in_place(dir: &Path, target: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("The folder {} could not be created: {e}", dir.display()))?;
    let partial = partial_path(target);
    let placed = write_executable(&partial, bytes)
        .map_err(|e| format!("{} could not be written: {e}", partial.display()))
        .and_then(|()| {
            std::fs::rename(&partial, target)
                .map_err(|e| format!("{} could not be replaced (is it running?): {e}", target.display()))
        });
    if placed.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    placed
}

fn write_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    // On disk before the rename makes it the tool.
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(EXECUTABLE_MODE))?;
    }
    Ok(())
}

fn partial_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(DOWNLOAD_SUFFIX);
    PathBuf::from(name)
}

/// The SHA-256 of the file at `path` in lower-case hex; `None` when there is no
/// readable file (it is then fetched, as if missing).
fn hash_file(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; HASH_BUFFER];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Some(hex::encode(hasher.finalize())),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// One file name, nothing that could leave the tools folder.
fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| format!("Internal error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_are_taken() {
        assert!(is_plain_name("yt-dlp.exe"));
        for bad in ["", "..", "a/b", "../yt-dlp", "/yt-dlp"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_partial_file_sits_beside_the_target() {
        let target = Path::new("tools").join("yt-dlp.exe");
        assert_eq!(partial_path(&target), Path::new("tools").join("yt-dlp.exe.download"));
    }
}
