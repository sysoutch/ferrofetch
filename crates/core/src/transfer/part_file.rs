//! The `<name>.part` file a transfer writes into before the final rename.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::constants::PART_SUFFIX;

pub struct PartFile {
    file: File,
    part_path: PathBuf,
    target: PathBuf,
}

/// `dir/name.zip` -> `dir/name.zip.part` (suffix is appended, never replaces the extension).
pub fn part_path_for(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

impl PartFile {
    /// Creates (or truncates) the part file, making missing parent folders first.
    /// With a known length the space is reserved up front so a full disk fails early.
    pub fn create(target: &Path, len: Option<u64>) -> io::Result<PartFile> {
        if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| with_path(e, "create folder", parent))?;
        }
        let part_path = part_path_for(target);
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&part_path)
            .map_err(|e| with_path(e, "create", &part_path))?;
        if let Some(len) = len {
            file.set_len(len).map_err(|e| with_path(e, "reserve space in", &part_path))?;
        }
        Ok(PartFile { file, part_path, target: target.to_path_buf() })
    }

    /// Opens an existing part file to continue it, keeping its contents.
    /// `None` when there is no file or its size is not `len`: then nothing in it can be trusted.
    pub fn reopen(target: &Path, len: u64) -> io::Result<Option<PartFile>> {
        let part_path = part_path_for(target);
        let file = match File::options().write(true).open(&part_path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if file.metadata()?.len() != len {
            return Ok(None);
        }
        Ok(Some(PartFile { file, part_path, target: target.to_path_buf() }))
    }

    /// Where the `.part` lives, for hashing it before the rename.
    pub fn path(&self) -> &Path {
        &self.part_path
    }

    /// Positional write: does not move a shared cursor, so chunks may write concurrently later.
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        #[cfg(feature = "test-util")]
        super::fault::check_write(&self.target, buf.len())?;
        write_all_at(&self.file, buf, offset)
    }

    /// Pushes written data to the disk, so a state file saved afterwards never claims
    /// bytes a power cut could still take away.
    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }

    /// Flushes and renames the part file onto the target, replacing an older file there.
    pub fn finish(self) -> io::Result<()> {
        self.file.sync_data()?;
        let PartFile { file, part_path, target } = self;
        drop(file); // Windows cannot rename an open file.
        std::fs::rename(&part_path, &target)
    }

    /// Like `finish`, after cutting the file to `len` (for downloads whose size was unknown).
    pub fn finish_with_len(self, len: u64) -> io::Result<()> {
        self.file.set_len(len)?;
        self.finish()
    }

    /// Deletes the part file (used when nothing worth resuming was written).
    pub fn discard(self) {
        let PartFile { file, part_path, .. } = self;
        drop(file);
        let _ = std::fs::remove_file(part_path);
    }
}

/// The OS message alone ("Not a directory") never says which path; the user needs it.
fn with_path(e: io::Error, action: &str, path: &Path) -> io::Error {
    io::Error::new(e.kind(), format!("cannot {action} {}: {e}", path.display()))
}

#[cfg(windows)]
fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_write(buf, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(buf, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_at_offsets_and_renames() {
        let dir = std::env::temp_dir().join(format!("ff-part-{}", std::process::id()));
        let target = dir.join("sub").join("f.bin");
        let part = PartFile::create(&target, Some(6)).unwrap();
        part.write_at(3, b"def").unwrap();
        part.write_at(0, b"abc").unwrap();
        assert!(part_path_for(&target).exists());
        part.finish().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"abcdef");
        assert!(!part_path_for(&target).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopen_keeps_contents_and_checks_size() {
        let dir = std::env::temp_dir().join(format!("ff-reopen-{}", std::process::id()));
        let target = dir.join("f.bin");
        assert!(PartFile::reopen(&target, 6).unwrap().is_none(), "missing file");

        let part = PartFile::create(&target, Some(6)).unwrap();
        part.write_at(0, b"abc").unwrap();
        drop(part);
        assert!(PartFile::reopen(&target, 7).unwrap().is_none(), "wrong size");

        let part = PartFile::reopen(&target, 6).unwrap().unwrap();
        part.write_at(3, b"def").unwrap();
        part.sync().unwrap();
        part.finish().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"abcdef");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
