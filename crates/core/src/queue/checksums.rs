//! Checksum files in a package (`.sfv`, `.md5`, `.sha1`, `.sha256`): once one is
//! downloaded, its entries become the checksums of its siblings, so each sibling's own
//! download is verified before its file appears. A sibling that finished before the
//! checksum file did is hashed now. Hashing and reading run off the engine task; the
//! link waiting for them stays `Downloading` (without a slot) until they report, so its
//! package is never announced finished while a verification still runs.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use ferrofetch_shared::{Checksum, LinkId, LinkState};

use super::actor::{unix_now, Actor};
use super::Internal;
use crate::constants::MAX_CHECKSUM_FILE_BYTES;
use crate::error::TransferError;
use crate::transfer::{is_checksum_file, parse_checksum_file, verify};

/// How hashing a finished file against its expected checksum ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VerifyOutcome {
    Match,
    Mismatch,
    /// The file could not be read; the text says why.
    Unreadable(String),
}

/// File jobs of this kind still running. Each job has a token, so a report for a link
/// that was reset, removed or finished again meanwhile is recognised as stale.
#[derive(Default)]
pub(super) struct Verifications {
    next: u64,
    /// Links whose own end waits for a job (reading a checksum file, or verifying the
    /// link's own file): the job's token.
    finishing: HashMap<LinkId, u64>,
    /// Finished siblings being verified for a checksum file: (checksum file, token).
    siblings: HashMap<LinkId, (LinkId, u64)>,
    /// Checksum file link -> siblings it still waits for.
    waiting: HashMap<LinkId, HashSet<LinkId>>,
}

impl Verifications {
    fn token(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

impl Actor {
    /// A run of `id` ended with the whole file on disk. `started_with` is the checksum
    /// the run verified against (if any).
    pub(super) fn run_finished(&mut self, id: LinkId, started_with: Option<Checksum>) {
        let Some(link) = self.model.link(id) else { return };
        if is_checksum_file(&link.name) {
            return self.read_checksum_file(id);
        }
        match link.checksum.clone() {
            // Learned while it downloaded (a checksum file finished meanwhile): the
            // download could not check it, so it is checked now.
            Some(sum) if started_with.as_ref() != Some(&sum) => {
                let token = self.verifications.token();
                self.verifications.finishing.insert(id, token);
                self.spawn_verify(id, token, sum);
            }
            _ => self.link_finished(id),
        }
    }

    fn read_checksum_file(&mut self, id: LinkId) {
        let Some(path) = self.model.target_of(id) else { return self.link_finished(id) };
        let token = self.verifications.token();
        self.verifications.finishing.insert(id, token);
        self.spawn_file_job(async move {
            let text = tokio::task::spawn_blocking(move || read_capped(&path))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            Internal::ChecksumFile { link: id, token, text }
        });
    }

    /// Gives each sibling named in the checksum file (any letter case) that has no
    /// checksum yet the one listed; finished siblings are verified before the checksum
    /// file's link is finished.
    pub(super) fn on_checksum_file(&mut self, id: LinkId, token: u64, text: Result<String, String>) {
        if self.verifications.finishing.get(&id) != Some(&token) {
            return;
        }
        self.verifications.finishing.remove(&id);
        let Some(link) = self.model.link(id).filter(|l| l.state == LinkState::Downloading) else {
            return self.schedule();
        };
        let entries = match text {
            Ok(text) => parse_checksum_file(&link.name, &text),
            Err(e) => {
                let reason = TransferError::Disk(format!("cannot read the checksum file: {e}")).to_string();
                self.settle(id, LinkState::Failed { reason });
                return self.schedule();
            }
        };
        let siblings: Vec<(LinkId, String, bool)> = self
            .model
            .links_of(link.package_id)
            .filter(|l| l.id != id && l.checksum.is_none())
            .map(|l| (l.id, l.name.to_lowercase(), l.state == LinkState::Finished))
            .collect();
        let mut to_verify = Vec::new();
        for (sibling, name, finished) in siblings {
            let Some((_, sum)) = entries.iter().find(|(n, _)| n.to_lowercase() == name) else { continue };
            if let Some(l) = self.model.link_mut(sibling) {
                l.checksum = Some(sum.clone());
            }
            self.touch_link(sibling);
            if finished {
                to_verify.push((sibling, sum.clone()));
            }
        }
        if to_verify.is_empty() {
            self.link_finished(id);
        } else {
            self.verifications.waiting.insert(id, to_verify.iter().map(|(s, _)| *s).collect());
            for (sibling, sum) in to_verify {
                let token = self.verifications.token();
                self.verifications.siblings.insert(sibling, (id, token));
                self.spawn_verify(sibling, token, sum);
            }
        }
        self.schedule();
    }

    fn spawn_verify(&mut self, id: LinkId, token: u64, sum: Checksum) {
        let Some(path) = self.model.target_of(id) else { return };
        self.spawn_file_job(async move {
            let outcome = match verify(&path, &sum).await {
                Ok(()) => VerifyOutcome::Match,
                Err(TransferError::Checksum) => VerifyOutcome::Mismatch,
                Err(e) => VerifyOutcome::Unreadable(e.to_string()),
            };
            Internal::Verified { link: id, token, outcome }
        });
    }

    /// A link's own file: finished on a match, failed otherwise. A sibling of a checksum
    /// file: failed on a mismatch (its file stays on disk; it keeps its `finished_at`,
    /// which marks the file as the link's own), and the checksum file's link
    /// finishes once the last of its siblings has reported.
    pub(super) fn on_verified(&mut self, id: LinkId, token: u64, outcome: VerifyOutcome) {
        if self.verifications.finishing.get(&id) == Some(&token) {
            self.verifications.finishing.remove(&id);
            if self.model.link(id).is_some_and(|l| l.state == LinkState::Downloading) {
                match failure(outcome) {
                    None => self.link_finished(id),
                    Some(reason) => {
                        // The run ended with the file under its final name: it is this
                        // link's own (see `Model::owns_finished_file`), so a retry
                        // replaces it and a reset deletes it.
                        if let Some(link) = self.model.link_mut(id) {
                            link.finished_at = Some(unix_now());
                        }
                        self.settle(id, LinkState::Failed { reason })
                    }
                }
            }
        } else if self.verifications.siblings.get(&id).is_some_and(|(_, t)| *t == token) {
            let Some((file, _)) = self.verifications.siblings.remove(&id) else { return };
            if let Some(reason) = failure(outcome) {
                // Reset or removed meanwhile: there is no finished file to judge.
                if self.model.link(id).is_some_and(|l| l.state == LinkState::Finished) {
                    self.settle(id, LinkState::Failed { reason });
                }
            }
            let last = self.verifications.waiting.get_mut(&file).is_some_and(|w| {
                w.remove(&id);
                w.is_empty()
            });
            if last {
                self.verifications.waiting.remove(&file);
                if self.model.link(file).is_some_and(|l| l.state == LinkState::Downloading) {
                    self.link_finished(file);
                }
            }
        }
        self.schedule();
    }
}

/// The reason a verification fails the link, `None` for a match.
fn failure(outcome: VerifyOutcome) -> Option<String> {
    match outcome {
        VerifyOutcome::Match => None,
        VerifyOutcome::Mismatch => Some(TransferError::Checksum.to_string()),
        VerifyOutcome::Unreadable(reason) => Some(reason),
    }
}

/// The start of the file as text; checksum files are small, anything longer is cut.
fn read_capped(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_CHECKSUM_FILE_BYTES).read_to_end(&mut bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
