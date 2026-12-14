//! One download from start to finish: probe the server, decide between resuming, a fresh
//! chunked transfer and one plain connection, dispatch to that path, and finish up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrofetch_shared::Checksum;
use reqwest::header::{HeaderName, ETAG, LAST_MODIFIED};
use reqwest::{Response, StatusCode};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::checksum::{checksum_from_headers, checksum_from_url, verify_part};
use super::chunks::{run_chunks, ChunksEnd};
use super::part_file::{part_path_for, PartFile};
use super::plan::{plan_chunks, ChunkRange};
use super::single::run_single;
use super::state_file::{self, TransferState};
use super::worker::{partial_range, ContentRange, Source};
use super::writer::Progress;
use crate::error::TransferError;
use crate::throttle::Limiter;

#[derive(Clone)]
pub struct DownloadRequest {
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub target: PathBuf,
    /// Most connections used at once; servers without usable ranges always get one.
    pub max_chunks: u8,
    pub basic_auth: Option<(String, String)>,
    /// Verified against the finished data before the rename. When `None`, a checksum in
    /// the link's `#fragment` or in the server's response headers is used if there is one.
    pub expected: Option<Checksum>,
}

/// Receives progress; implemented by the queue so the engine stays UI-agnostic.
pub trait ProgressSink: Send + Sync {
    fn add(&self, bytes: u64);
    fn set_total(&self, total: Option<u64>);
    fn set_connections(&self, n: u8);
    /// The whole count so far, for a transfer that learns it as a figure (an external
    /// program's progress lines) instead of as added bytes. Ignored unless implemented.
    fn set_loaded(&self, _bytes: u64) {}
}

/// Downloads `req.url` into `req.target` and returns the final path.
///
/// When the server honours ranges, the file is fetched in up to `max_chunks` parallel
/// ranges and progress is kept in `<target>.part.state`, so a later call continues where
/// this one stopped, unless the remote file changed (size, ETag or Last-Modified).
/// While it runs, every further ranged request is conditional on the validator the
/// first answer carried (`If-Range`), so a file replaced on the server mid-run is
/// noticed even at the same size, and the download starts over instead of mixing two files.
/// On cancel or a failure after bytes were written, the `.part` (and state) stay for that
/// resume; after a failure with nothing written they are removed. A checksum mismatch
/// ends with `Checksum` and removes them too, as resuming would only rebuild the bad bytes.
pub async fn run_download(
    client: &reqwest::Client,
    req: DownloadRequest,
    sink: Arc<dyn ProgressSink>,
    limiter: Arc<Limiter>,
    cancel: CancellationToken,
) -> Result<PathBuf, TransferError> {
    let result = download(client, req, sink.clone(), limiter, cancel).await;
    // The UI shows this number, and no connection outlives the call, whatever the outcome.
    sink.set_connections(0);
    result
}

/// How often one call starts over because the server turned out to have another file
/// under the address (a worker's conditional range came back as the whole file). After
/// that the file is fetched on one plain connection, which cannot mix two files; this
/// also keeps a server whose validators differ from answer to answer usable.
const MAX_CHANGED_RESTARTS: u32 = 1;

/// How one pass over the server ended.
enum Pass {
    Done(PathBuf),
    /// The file changed while it was being downloaded; nothing on disk can be kept.
    Changed(Progress),
}

/// `run_download` without the final connection reset, so every early return is covered.
async fn download(
    client: &reqwest::Client,
    req: DownloadRequest,
    sink: Arc<dyn ProgressSink>,
    limiter: Arc<Limiter>,
    cancel: CancellationToken,
) -> Result<PathBuf, TransferError> {
    let source = Source {
        client: client.clone(),
        url: req.url.clone(),
        headers: req.headers.clone(),
        basic_auth: req.basic_auth.clone(),
        // The probe is never conditional: its own answer says which file is there.
        validator: None,
    };
    let mut ctx = Context { source, target: req.target.clone(), limiter, cancel, expected: None };
    let mut progress = Progress::new(sink);
    for _ in 0..=MAX_CHANGED_RESTARTS {
        // The saved state still names the old file, so the pass after a change takes
        // the path of any resume that finds a changed file: it starts from zero.
        match pass(&mut ctx, &req, progress).await? {
            Pass::Done(path) => return Ok(path),
            Pass::Changed(kept) => progress = kept,
        }
    }
    run_single(&ctx, None, progress).await
}

/// Probes the server and runs the path its answer calls for.
async fn pass(ctx: &mut Context, req: &DownloadRequest, progress: Progress) -> Result<Pass, TransferError> {
    let saved = {
        let target = req.target.clone();
        blocking(move || saved_state(&target)).await?
    };
    // Ask for what the first worker would ask for: if the answer checks out, it is that
    // chunk's connection, so neither a fresh nor a resumed download spends a request on probing.
    let probe_range = match saved.as_ref().map(first_missing) {
        Some(Some(chunk)) => (chunk.next_offset(), Some(chunk.end)),
        // Saved progress says everything is on disk (stopped just before the rename):
        // one byte is enough to confirm the file is unchanged.
        Some(None) => (0, Some(0)),
        None => (0, None),
    };
    let probe_at = probe_range.0;
    let probe = ctx.source.get(Some(probe_range), &ctx.cancel).await?;
    let status = probe.status();
    // Where the expected checksum comes from, most deliberate first: the caller, the link.
    let mut expected = req.expected.clone().or_else(|| checksum_from_url(&req.url));
    if expected.is_none() && covers_whole_file(&probe) {
        expected = checksum_from_headers(probe.headers());
    }
    ctx.expected = expected;

    if status == StatusCode::PARTIAL_CONTENT {
        // Ranges are trusted only when the answer starts where asked and states the size.
        return match partial_range(&probe, probe_at) {
            Some(ContentRange { last, total: Some(total), .. }) => {
                let ranged = Ranged {
                    total,
                    max_chunks: req.max_chunks,
                    url: req.url.to_string(),
                    saved,
                    probe_span: (probe_at, last),
                };
                run_ranged(ctx, ranged, probe, progress).await
            }
            _ => {
                drop(probe);
                run_single(ctx, None, progress).await.map(Pass::Done)
            }
        };
    }
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        // An empty file, or one shorter than the saved progress: fetch it plainly.
        drop(probe);
        return run_single(ctx, None, progress).await.map(Pass::Done);
    }
    if !status.is_success() {
        return Err(TransferError::Http(status.as_u16()));
    }
    // A plain 200: the server ignored the range and is sending the whole file. Use it.
    run_single(ctx, Some(probe), progress).await.map(Pass::Done)
}

/// What every phase of one download shares.
pub(super) struct Context {
    pub source: Source,
    pub target: PathBuf,
    pub limiter: Arc<Limiter>,
    pub cancel: CancellationToken,
    /// What the finished data must hash to, if known.
    pub expected: Option<Checksum>,
}

/// Checksum headers describe the whole file, so they are only trusted from an answer that
/// carries all of it: a plain 200, or a 206 from byte 0 to the end (a resumed probe asks
/// for a later slice, and `Content-MD5` of a slice would wrongly fail the download).
fn covers_whole_file(probe: &Response) -> bool {
    match probe.status() {
        StatusCode::OK => true,
        StatusCode::PARTIAL_CONTENT => matches!(
            partial_range(probe, 0),
            Some(ContentRange { last, total: Some(total), .. }) if last + 1 == total
        ),
        _ => false,
    }
}

/// What the probe established for a server whose ranges can be trusted.
struct Ranged {
    total: u64,
    max_chunks: u8,
    url: String,
    saved: Option<TransferState>,
    /// First and last byte of the probe's answer; it serves the chunk it fully covers.
    probe_span: (u64, u64),
}

/// Disk work runs on the blocking pool, never on the async workers.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, TransferError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| TransferError::Disk(e.to_string()))
}

/// The saved state, but only alongside its `.part`: either one alone proves nothing.
fn saved_state(target: &Path) -> Option<TransferState> {
    part_path_for(target).exists().then(|| state_file::load(target)).flatten()
}

fn first_missing(state: &TransferState) -> Option<&ChunkRange> {
    state.chunks.iter().find(|c| !c.is_complete())
}

fn header_text(response: &Response, name: HeaderName) -> Option<String> {
    response.headers().get(name)?.to_str().ok().map(str::to_string)
}

async fn run_ranged(
    ctx: &Context,
    ranged: Ranged,
    probe: Response,
    mut progress: Progress,
) -> Result<Pass, TransferError> {
    let fresh = TransferState {
        url: ranged.url,
        total: Some(ranged.total),
        etag: header_text(&probe, ETAG),
        last_modified: header_text(&probe, LAST_MODIFIED),
        chunks: plan_chunks(ranged.total, ranged.max_chunks).chunks,
    };
    // Continuing is safe only if the server still describes the very same file.
    let resumable = ranged.saved.filter(|s| {
        s.total == fresh.total && s.etag == fresh.etag && s.last_modified == fresh.last_modified
    });
    let (part, state) = {
        let target = ctx.target.clone();
        blocking(move || open_part(&target, resumable, fresh)).await??
    };

    progress.sink.set_total(Some(ranged.total));
    // Bytes already on disk count toward this run's progress, reported once up front.
    progress.advance_to(state.done());

    match run_chunks(ctx, state, part, (ranged.probe_span, probe), progress).await? {
        ChunksEnd::Finished(part) => {
            let part = verify_part(part, &ctx.target, ctx.expected.as_ref()).await?;
            let target = ctx.target.clone();
            blocking(move || -> std::io::Result<()> {
                part.finish()?;
                // Only after the rename: a crash in between leaves a state without a
                // `.part`, which the next run ignores. A failed removal is ignored for the
                // same reason; the file is complete, and any later rewrite of this `.part`
                // must remove the state first and refuses to start if it cannot.
                let _ = state_file::remove(&target);
                Ok(())
            })
            .await??;
            Ok(Pass::Done(ctx.target.clone()))
        }
        ChunksEnd::Failed { part, error, written } => {
            if written == 0 && error != TransferError::Cancelled {
                let target = ctx.target.clone();
                let _ = blocking(move || {
                    part.discard();
                    // With the `.part` gone a leftover state is ignored (see above).
                    let _ = state_file::remove(&target);
                })
                .await;
            }
            Err(error)
        }
        ChunksEnd::Fallback { part, progress } => {
            // The ranges cannot be trusted after all: start over on one plain connection.
            // The single path recreates the `.part` and removes the state file.
            drop(part);
            run_single(ctx, None, progress).await.map(Pass::Done)
        }
        ChunksEnd::Changed { part, progress } => {
            // The `.part` holds bytes of a file the server no longer has. It is closed
            // here; the next pass truncates it (and removes its state first).
            drop(part);
            Ok(Pass::Changed(progress))
        }
    }
}

/// Reopens the `.part` for `resumable`, or starts a fresh one for `fresh`.
fn open_part(
    target: &Path,
    resumable: Option<TransferState>,
    fresh: TransferState,
) -> std::io::Result<(PartFile, TransferState)> {
    let total = fresh.total.unwrap_or(0);
    if let Some(mut state) = resumable {
        if let Some(part) = PartFile::reopen(target, total)? {
            state.url = fresh.url;
            return Ok((part, state));
        }
    }
    // Before truncating: a stale state must never outlive the bytes it describes.
    state_file::remove(target)?;
    Ok((PartFile::create(target, Some(total))?, fresh))
}
