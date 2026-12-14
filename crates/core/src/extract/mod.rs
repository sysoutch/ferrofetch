//! Finding archives among finished files and unpacking them.
//!
//! `detect_archives` groups file names into archive sets (all volumes of one archive);
//! `extract` unpacks one set into a folder. Every entry name becomes a path only through
//! `safe_join`, every entry is written under a temporary name and renamed into place when
//! complete, and the blocking archive code runs off the async runtime. Formats live in
//! their own files; this file holds the shared types and the one entry point.

mod compressed;
mod detect;
#[cfg(feature = "test-util")]
pub mod fault;
mod passwords;
mod rar;
mod rar_redirects;
mod runner;
mod safe_path;
mod sevenz;
mod split;
mod tar;
mod zip;

use std::path::{Path, PathBuf};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use detect::{archive_stem, detect_archives, output_name};
pub use passwords::password_candidates;
pub use safe_path::safe_join;

use passwords::Probe;
use runner::Runner;

/// The archive formats that are recognised, by file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveKind {
    Zip,
    SevenZ,
    Rar,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    /// A single gzip-compressed file that is not a tar.
    Gz,
    Bz2,
    Xz,
    /// A file cut into numbered pieces (`name.ext.001`, `.002` ...), joined back together.
    Split,
}

impl ArchiveKind {
    /// Whether the format can carry a password at all; the others are never probed.
    fn can_encrypt(self) -> bool {
        matches!(self, ArchiveKind::Zip | ArchiveKind::SevenZ | ArchiveKind::Rar)
    }
}

/// One archive: its first volume and every volume in order (the first included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveSet {
    pub kind: ArchiveKind,
    pub first: PathBuf,
    pub parts: Vec<PathBuf>,
}

/// Why an archive was not unpacked. The texts never contain a password.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExtractError {
    /// A password opened the archive but did not fit every entry.
    #[error("The password does not fit every file in the archive")]
    WrongPassword,
    /// The archive is encrypted and none of the passwords given fits.
    #[error("A password is needed to unpack the archive")]
    NeedsPassword,
    #[error("The archive is damaged or not supported: {0}")]
    Corrupt(String),
    #[error("The files could not be written: {0}")]
    Disk(String),
    #[error("Unpacking was cancelled")]
    Cancelled,
}

/// What an extraction that ended well did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractOutcome {
    /// Files written, under their final names.
    pub files: Vec<PathBuf>,
    /// Entry names refused because they would leave the target folder, are reserved on
    /// Windows, or are links; nothing was written for them.
    pub skipped_unsafe: Vec<String>,
    /// The password the archive opened with; `None` when it needs none.
    pub password_used: Option<String>,
}

/// Unpacks `set` into `target` (created if missing). `passwords` are tried in order, each
/// once, when the archive is encrypted. An existing file is kept and its entry skipped
/// unless `overwrite`. `progress` hears the whole percent done each time it changes.
///
/// Returns only once the blocking work has stopped: after a cancel (or this future being
/// dropped) the entry being written is removed, and no partial file is ever left under
/// its final name. Files completed before the stop stay.
pub async fn extract(
    set: &ArchiveSet,
    target: &Path,
    passwords: &[String],
    overwrite: bool,
    progress: impl Fn(u8) + Send + Sync,
    cancel: CancellationToken,
) -> Result<ExtractOutcome, ExtractError> {
    // A child token: dropping this future stops the work without cancelling the
    // caller's token, which may be shared with other work.
    let inner = cancel.child_token();
    let _stop_if_dropped = inner.clone().drop_guard();
    let (tx, mut rx) = mpsc::unbounded_channel::<u8>();
    let job = Job {
        set: set.clone(),
        target: target.to_path_buf(),
        passwords: passwords.to_vec(),
        overwrite,
        cancel: inner,
        progress: tx,
    };
    let mut work = tokio::task::spawn_blocking(move || run(job));
    loop {
        tokio::select! {
            // Progress first, so the last percent is heard before the result.
            biased;
            Some(percent) = rx.recv() => progress(percent),
            ended = &mut work => {
                while let Ok(percent) = rx.try_recv() {
                    progress(percent);
                }
                return ended.unwrap_or_else(|e| {
                    Err(ExtractError::Corrupt(format!("unpacking stopped unexpectedly: {e}")))
                });
            }
        }
    }
}

/// Everything the blocking side needs, owned.
struct Job {
    set: ArchiveSet,
    target: PathBuf,
    passwords: Vec<String>,
    overwrite: bool,
    cancel: CancellationToken,
    progress: mpsc::UnboundedSender<u8>,
}

fn run(job: Job) -> Result<ExtractOutcome, ExtractError> {
    let Job { set, target, passwords, overwrite, cancel, progress } = job;
    if cancel.is_cancelled() {
        return Err(ExtractError::Cancelled);
    }
    let password = if set.kind.can_encrypt() {
        passwords::choose(&passwords, |pw| probe(&set, pw, &cancel))?
    } else {
        None
    };
    let mut out = Runner::new(&set.first, &target, overwrite, cancel, progress)?;
    let pw = password.as_deref();
    match set.kind {
        ArchiveKind::Zip => zip::unpack(&set, pw, &mut out)?,
        ArchiveKind::SevenZ => sevenz::unpack(&set, pw, &mut out)?,
        ArchiveKind::Rar => rar::unpack(&set, pw, &mut out)?,
        ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
            tar::unpack(&set, &mut out)?
        }
        ArchiveKind::Gz | ArchiveKind::Bz2 | ArchiveKind::Xz => compressed::unpack(&set, &mut out)?,
        ArchiveKind::Split => split::unpack(&set, &mut out)?,
    }
    Ok(out.finish(password))
}

/// Whether `password` (or none) opens `set`, for the formats that can be encrypted.
fn probe(set: &ArchiveSet, password: Option<&str>, cancel: &CancellationToken) -> Result<Probe, ExtractError> {
    if cancel.is_cancelled() {
        return Err(ExtractError::Cancelled);
    }
    match set.kind {
        ArchiveKind::Zip => zip::probe(set, password, cancel),
        ArchiveKind::SevenZ => sevenz::probe(set, password, cancel),
        ArchiveKind::Rar => rar::probe(set, password),
        _ => Ok(Probe::Fits),
    }
}
