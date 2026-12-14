//! Writes the entries of one archive out, the same way for every format: names through
//! `safe_join`, folders without following links, each file under a temporary name until
//! it is complete, copies in bounded blocks with a cancel check between them, progress
//! as whole percents. Dropping the runner removes a file still being written, so an
//! error or a cancel never leaves a partial file behind.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::safe_path::{is_link_at, names_the_root, prepare_dir, safe_join, Prepared};
use super::{ExtractError, ExtractOutcome};
use crate::constants::{EXTRACT_BLOCK, EXTRACT_TEMP_ATTEMPTS, EXTRACT_TEMP_SUFFIX};

/// Percent reported when the work is complete.
const ALL_DONE: u8 = 100;

/// Where an entry goes, or why nothing is written for it.
pub(super) enum Target {
    Write(PathBuf),
    /// Unsafe (already recorded) or kept because a file is there and `overwrite` is off.
    Skip,
}

pub(super) struct Runner {
    /// The archive's first volume; names it in the test seam.
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    archive: PathBuf,
    root: PathBuf,
    overwrite: bool,
    cancel: CancellationToken,
    progress: mpsc::UnboundedSender<u8>,
    /// Units of work in all (bytes written, or bytes of the archive read; see `source`).
    total: u64,
    /// Bytes written so far.
    written: u64,
    /// Set for stream formats: bytes of the archive read so far, which is what progress
    /// then follows, since the unpacked size is not known in advance.
    source: Option<Arc<AtomicU64>>,
    last_percent: Option<u8>,
    files: Vec<PathBuf>,
    skipped_unsafe: Vec<String>,
    /// The temporary file being written; removed when the runner is dropped before it
    /// was renamed into place.
    temp: Option<PathBuf>,
    buf: Vec<u8>,
}

impl Runner {
    pub fn new(
        archive: &Path,
        root: &Path,
        overwrite: bool,
        cancel: CancellationToken,
        progress: mpsc::UnboundedSender<u8>,
    ) -> Result<Runner, ExtractError> {
        std::fs::create_dir_all(root).map_err(|e| disk(root, e))?;
        Ok(Runner {
            archive: archive.to_path_buf(),
            root: root.to_path_buf(),
            overwrite,
            cancel,
            progress,
            total: 0,
            written: 0,
            source: None,
            last_percent: None,
            files: Vec::new(),
            skipped_unsafe: Vec::new(),
            temp: None,
            buf: vec![0; EXTRACT_BLOCK],
        })
    }

    pub fn set_total(&mut self, total: u64) {
        self.total = total;
    }

    /// Progress follows the bytes `counter` counts (the archive read so far) out of `total`.
    pub fn follow_source(&mut self, counter: Arc<AtomicU64>, total: u64) {
        self.source = Some(counter);
        self.total = total;
    }

    pub fn check_cancel(&self) -> Result<(), ExtractError> {
        if self.cancel.is_cancelled() {
            Err(ExtractError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Records an entry that is not written because writing it would not be safe.
    pub fn refuse(&mut self, name: &str) {
        self.skipped_unsafe.push(name.to_string());
    }

    /// Work done without writing (an entry skipped, or written by a library): `n` units.
    pub fn advance(&mut self, n: u64) {
        self.written = self.written.saturating_add(n);
        self.report();
    }

    /// A folder entry: made (with its parents) unless its name is unsafe.
    pub fn dir(&mut self, name: &str) -> Result<(), ExtractError> {
        if names_the_root(name) {
            return Ok(());
        }
        let Some(path) = safe_join(&self.root, name) else {
            self.refuse(name);
            return Ok(());
        };
        match prepare_dir(&self.root, &path).map_err(|e| disk(&path, e))? {
            Prepared::Ready => Ok(()),
            Prepared::ThroughLink => {
                self.refuse(name);
                Ok(())
            }
        }
    }

    /// Where the file entry `name` goes; its folder is made. Unsafe names, folders that
    /// pass through a link and a link at the target itself are refused; an existing file
    /// is kept unless `overwrite`.
    pub fn target(&mut self, name: &str) -> Result<Target, ExtractError> {
        let Some(path) = safe_join(&self.root, name) else {
            self.refuse(name);
            return Ok(Target::Skip);
        };
        let parent = path.parent().unwrap_or(&self.root).to_path_buf();
        if prepare_dir(&self.root, &parent).map_err(|e| disk(&parent, e))? == Prepared::ThroughLink
            || is_link_at(&path)
        {
            self.refuse(name);
            return Ok(Target::Skip);
        }
        if !self.overwrite && std::fs::symlink_metadata(&path).is_ok() {
            return Ok(Target::Skip);
        }
        Ok(Target::Write(path))
    }

    /// `target` and `write` in one: the entry's bytes, read from `reader`, end up in its
    /// file. Nothing is read for an entry that is skipped.
    pub fn entry(
        &mut self,
        name: &str,
        reader: &mut dyn Read,
        read_error: impl Fn(io::Error) -> ExtractError,
    ) -> Result<(), ExtractError> {
        match self.target(name)? {
            Target::Write(path) => self.write(&path, reader, read_error),
            Target::Skip => Ok(()),
        }
    }

    /// Copies `reader` into a temporary file beside `path` in blocks, then renames it to
    /// `path`. Read errors are turned into an error by `read_error`; write errors are
    /// `Disk` errors (a full volume among them).
    pub fn write(
        &mut self,
        path: &Path,
        reader: &mut dyn Read,
        read_error: impl Fn(io::Error) -> ExtractError,
    ) -> Result<(), ExtractError> {
        let (temp, mut file) = self.begin(path)?;
        let mut this_entry: u64 = 0;
        loop {
            self.check_cancel()?;
            let n = match reader.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(read_error(e)),
            };
            file.write_all(&self.buf[..n]).map_err(|e| disk(&temp, e))?;
            this_entry += n as u64;
            if self.source.is_none() {
                self.written += n as u64;
            }
            self.report();
            #[cfg(feature = "test-util")]
            if this_entry >= crate::constants::EXTRACT_BLOCK as u64 {
                super::fault::after_block(&self.archive, &self.cancel);
            }
        }
        // Read only by the test seam above.
        let _ = this_entry;
        file.flush().map_err(|e| disk(&temp, e))?;
        drop(file);
        self.complete(path)
    }

    /// Reserves a temporary name beside `path` and opens it; the runner removes it unless
    /// `complete` renames it into place.
    pub fn begin(&mut self, path: &Path) -> Result<(PathBuf, File), ExtractError> {
        let dir = path.parent().unwrap_or(&self.root);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut last_error = None;
        for attempt in 0..EXTRACT_TEMP_ATTEMPTS {
            let temp_name = if attempt == 0 {
                format!("{name}{EXTRACT_TEMP_SUFFIX}")
            } else {
                format!("{name}.{attempt}{EXTRACT_TEMP_SUFFIX}")
            };
            let temp = dir.join(temp_name);
            // `create_new` never opens an existing file or follows a link.
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => {
                    self.temp = Some(temp.clone());
                    return Ok((temp, file));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last_error = Some(e),
                Err(e) => return Err(disk(&temp, e)),
            }
        }
        let e = last_error.unwrap_or_else(|| io::Error::other("no free temporary name"));
        Err(disk(path, e))
    }

    /// The temporary file of the current entry is complete: it becomes `path`. With
    /// `overwrite` off, a file that appeared at `path` meanwhile is kept and the
    /// temporary one dropped.
    pub fn complete(&mut self, path: &Path) -> Result<(), ExtractError> {
        let Some(temp) = self.temp.take() else { return Ok(()) };
        if !self.overwrite && std::fs::symlink_metadata(path).is_ok() {
            let _ = std::fs::remove_file(&temp);
            return Ok(());
        }
        if let Err(e) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(disk(path, e));
        }
        self.files.push(path.to_path_buf());
        Ok(())
    }

    /// The temporary file of the current entry is not wanted after all: it is deleted.
    pub fn discard(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = std::fs::remove_file(temp);
        }
    }

    /// Sends the whole percent done when it changed.
    fn report(&mut self) {
        let done = match &self.source {
            Some(counter) => counter.load(Ordering::Relaxed),
            None => self.written,
        };
        let percent = match self.total {
            0 => 0,
            total => (done.min(total) * u64::from(ALL_DONE) / total) as u8,
        };
        self.send(percent);
    }

    fn send(&mut self, percent: u8) {
        if self.last_percent.is_none_or(|last| percent > last) {
            self.last_percent = Some(percent);
            let _ = self.progress.send(percent);
        }
    }

    pub fn finish(mut self, password_used: Option<String>) -> ExtractOutcome {
        self.send(ALL_DONE);
        ExtractOutcome {
            files: std::mem::take(&mut self.files),
            skipped_unsafe: std::mem::take(&mut self.skipped_unsafe),
            password_used,
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = std::fs::remove_file(temp);
        }
    }
}

/// A write error, with the path it happened at.
pub(super) fn disk(path: &Path, e: io::Error) -> ExtractError {
    ExtractError::Disk(format!("{}: {e}", path.display()))
}

/// A read or decode error of the archive.
pub(super) fn corrupt(e: impl std::fmt::Display) -> ExtractError {
    ExtractError::Corrupt(e.to_string())
}

/// Counts the bytes read through it, for progress of stream formats.
pub(super) struct Counted<R> {
    inner: R,
    count: Arc<AtomicU64>,
}

impl<R: Read> Counted<R> {
    pub fn new(inner: R) -> (Counted<R>, Arc<AtomicU64>) {
        let count = Arc::new(AtomicU64::new(0));
        (Counted { inner, count: count.clone() }, count)
    }
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}
