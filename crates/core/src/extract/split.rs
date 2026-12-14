//! Volumes read as one stream, and plain split files (`name.ext.001`, `.002` ...) joined
//! back into `name.ext`. Archives cut into numbered pieces (`x.7z.001`, `x.zip.001`) are
//! read through the same joined stream by their own format.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

use super::detect::archive_stem;
use super::runner::{corrupt, Runner};
use super::{ArchiveSet, ExtractError};

/// Every volume of a set, in order, as one readable and seekable stream.
pub(super) struct Volumes {
    files: Vec<File>,
    /// Where each volume starts in the joined stream.
    starts: Vec<u64>,
    len: u64,
    pos: u64,
}

impl Volumes {
    pub fn open(parts: &[PathBuf]) -> Result<Volumes, ExtractError> {
        let mut files = Vec::with_capacity(parts.len());
        let mut starts = Vec::with_capacity(parts.len());
        let mut len = 0u64;
        for part in parts {
            let file = File::open(part).map_err(|e| corrupt(format!("{}: {e}", part.display())))?;
            let size = file.metadata().map_err(|e| corrupt(format!("{}: {e}", part.display())))?.len();
            starts.push(len);
            len += size;
            files.push(file);
        }
        Ok(Volumes { files, starts, len, pos: 0 })
    }

    pub fn len(&self) -> u64 {
        self.len
    }
}

impl Read for Volumes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        // The last volume starting at or before `pos`; empty volumes are passed over.
        let index = self.starts.partition_point(|&s| s <= self.pos) - 1;
        let start = self.starts[index];
        let end = self.starts.get(index + 1).copied().unwrap_or(self.len);
        let want = buf.len().min(usize::try_from(end - self.pos).unwrap_or(usize::MAX));
        let file = &mut self.files[index];
        file.seek(SeekFrom::Start(self.pos - start))?;
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a volume is shorter than it was"));
        }
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Volumes {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        let target = target.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.pos = target;
        Ok(target)
    }
}

/// Joins the pieces into one file named like the set without its piece number.
pub(super) fn unpack(set: &ArchiveSet, out: &mut Runner) -> Result<(), ExtractError> {
    let mut volumes = Volumes::open(&set.parts)?;
    out.set_total(volumes.len());
    out.entry(&archive_stem(set), &mut volumes, corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_read_and_seek_across_borders() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut parts = Vec::new();
        for (i, chunk) in [&b"abc"[..], b"", b"defg", b"h"].iter().enumerate() {
            let p = tmp.path().join(format!("x.{i}"));
            std::fs::write(&p, chunk).unwrap();
            parts.push(p);
        }
        let mut v = Volumes::open(&parts).unwrap();
        let mut all = Vec::new();
        v.read_to_end(&mut all).unwrap();
        assert_eq!(all, b"abcdefgh");
        v.seek(SeekFrom::End(-3)).unwrap();
        let mut tail = String::new();
        v.read_to_string(&mut tail).unwrap();
        assert_eq!(tail, "fgh");
        v.seek(SeekFrom::Start(2)).unwrap();
        let mut two = [0u8; 2];
        v.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"cd");
        assert!(v.seek(SeekFrom::Current(-10)).is_err());
    }
}
