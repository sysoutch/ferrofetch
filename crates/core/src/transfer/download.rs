//! One download from start to finish: probe the server, resume or plan chunks, run the
//! chunk workers (or one plain connection when ranges cannot be trusted), then rename.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrofetch_shared::Checksum;
use reqwest::header::{HeaderName, ETAG, LAST_MODIFIED};
use reqwest::{Response, StatusCode};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::part_file::{part_path_for, PartFile};
use super::plan::{plan_chunks, ChunkRange};
use super::state_file::{self, TransferState};
use super::worker::{
    partial_range, pump, ChunkFailure, ChunkWorker, ContentRange, PumpError, Source,
};
use super::writer::{spawn_writer, Persist, Progress};
use crate::error::TransferError;
use crate::throttle::Limiter;

pub struct DownloadRequest {
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub target: PathBuf,
    /// Most connections used at once; servers without usable ranges always get one.
    pub max_chunks: u8,
    pub basic_auth: Option<(String, String)>,
    /// Carried but not yet verified.
    pub expected: Option<Checksum>,
}

/// Receives progress; implemented by the queue so the engine stays UI-agnostic.
pub trait ProgressSink: Send + Sync {
    fn add(&self, bytes: u64);
    fn set_total(&self, total: Option<u64>);
    fn set_connections(&self, n: u8);
}

/// Downloads `req.url` into `req.target` and returns the final path.
///
/// When the server honours ranges, the file is fetched in up to `max_chunks` parallel
/// ranges and progress is kept in `<target>.part.state`, so a later call continues where
/// this one stopped, unless the remote file changed (size, ETag or Last-Modified).
/// On cancel or a failure after bytes were written, the `.part` (and state) stay for that
/// resume; after a failure with nothing written they are removed.
pub async fn run_download(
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
    };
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
    let probe = source.get(Some(probe_range), &cancel).await?;
    let status = probe.status();
    let ctx = Context { source, target: req.target, limiter, cancel };
    let progress = Progress::new(sink);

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
                run_ranged(&ctx, ranged, probe, progress).await
            }
            _ => {
                drop(probe);
                run_single(&ctx, None, progress).await
            }
        };
    }
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        // An empty file, or one shorter than the saved progress: fetch it plainly.
        drop(probe);
        return run_single(&ctx, None, progress).await;
    }
    if !status.is_success() {
        return Err(TransferError::Http(status.as_u16()));
    }
    // A plain 200: the server ignored the range and is sending the whole file. Use it.
    run_single(&ctx, Some(probe), progress).await
}

/// What every phase of one download shares.
struct Context {
    source: Source,
    target: PathBuf,
    limiter: Arc<Limiter>,
    cancel: CancellationToken,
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
async fn blocking<T: Send + 'static>(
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
) -> Result<PathBuf, TransferError> {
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
            Ok(ctx.target.clone())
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
            run_single(ctx, None, progress).await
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

enum ChunksEnd {
    Finished(PartFile),
    Failed { part: PartFile, error: TransferError, written: u64 },
    /// A worker got an answer that ignores or misplaces its range.
    Fallback { part: PartFile, progress: Progress },
}

/// Runs one worker per unfinished chunk and waits for all of them. The first real failure
/// (or a refused range) stops the siblings; nothing returns before every worker and the
/// writer have stopped, so no stray task can touch the files afterwards.
async fn run_chunks(
    ctx: &Context,
    state: TransferState,
    part: PartFile,
    probe: ((u64, u64), Response),
    progress: Progress,
) -> Result<ChunksEnd, TransferError> {
    let sink = progress.sink.clone();
    let workers_cancel = ctx.cancel.child_token();
    let total = state.total.unwrap_or(0);
    let persist = Persist { target: ctx.target.clone(), state: state.clone() };
    let (tx, writer) = spawn_writer(part, state.chunks.clone(), Some(persist), progress);

    let mut probe = Some(probe);
    let mut workers = JoinSet::new();
    for (index, range) in state.chunks.into_iter().enumerate() {
        if range.is_complete() {
            continue;
        }
        // Only an answer that starts at this chunk's gap and reaches its end can stand in
        // for the worker's own request; a shorter one would just cost it a retry.
        let first = probe
            .take_if(|((first, last), _)| *first == range.next_offset() && *last >= range.end)
            .map(|(_, r)| r);
        workers.spawn(
            ChunkWorker {
                source: ctx.source.clone(),
                index,
                range,
                total,
                first,
                tx: tx.clone(),
                limiter: ctx.limiter.clone(),
                cancel: workers_cancel.clone(),
            }
            .run(),
        );
    }
    // Unused (nothing left to fetch, or the plan changed): close that connection.
    drop(probe);
    // Only the workers hold senders now, so the writer ends when the last worker does.
    drop(tx);

    let connections = |n: usize| u8::try_from(n).unwrap_or(u8::MAX);
    let mut live = workers.len();
    if live > 0 {
        sink.set_connections(connections(live));
    }
    let mut first_error = None;
    let mut refused = false;
    while let Some(joined) = workers.join_next().await {
        live -= 1;
        // The last worker leaves the count as it was; the queue clears it with the state.
        if live > 0 {
            sink.set_connections(connections(live));
        }
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(ChunkFailure::RangeRefused)) => {
                refused = true;
                workers_cancel.cancel();
            }
            // Stopped by us or by the user; which one is decided below.
            Ok(Err(ChunkFailure::Failed(TransferError::Cancelled))) => {}
            Ok(Err(ChunkFailure::Failed(e))) => {
                first_error.get_or_insert(e);
                workers_cancel.cancel();
            }
            Err(e) => {
                first_error.get_or_insert(TransferError::Network(format!("chunk worker stopped: {e}")));
                workers_cancel.cancel();
            }
        }
    }

    let end = writer.await.map_err(|e| TransferError::Disk(format!("disk writer stopped: {e}")))?;
    let written = end.written();
    let complete = end.chunks.iter().all(ChunkRange::is_complete);
    let failed = |part, error| Ok(ChunksEnd::Failed { part, error, written });
    // A disk error explains any worker that failed for lack of a writer, so it wins.
    if let Err(e) = end.result {
        return failed(end.part, e.into());
    }
    if ctx.cancel.is_cancelled() {
        return failed(end.part, TransferError::Cancelled);
    }
    if refused {
        return Ok(ChunksEnd::Fallback { part: end.part, progress: end.progress });
    }
    if let Some(e) = first_error {
        return failed(end.part, e);
    }
    if !complete {
        let e = TransferError::Network("transfer stopped before every range arrived".into());
        return failed(end.part, e);
    }
    Ok(ChunksEnd::Finished(end.part))
}

/// One plain connection from byte 0, no state file and no resume: for servers without
/// usable ranges or without a known size. `response` is used when the probe already is
/// such an answer; otherwise a plain GET is sent.
async fn run_single(
    ctx: &Context,
    response: Option<Response>,
    progress: Progress,
) -> Result<PathBuf, TransferError> {
    let response = match response {
        Some(r) => r,
        None => {
            let r = ctx.source.get(None, &ctx.cancel).await?;
            if !r.status().is_success() {
                return Err(TransferError::Http(r.status().as_u16()));
            }
            r
        }
    };
    let total = response.content_length();
    progress.sink.set_total(total);
    progress.sink.set_connections(1);

    let part = {
        let target = ctx.target.clone();
        blocking(move || {
            // Any earlier ranged progress is void: this path rewrites the file from zero,
            // so the state must be gone before the `.part` is truncated.
            state_file::remove(&target)?;
            PartFile::create(&target, total)
        })
        .await??
    };
    // One open-ended range purely for counting what reached the disk.
    let whole = ChunkRange { start: 0, end: u64::MAX, done: 0 };
    let (tx, writer) = spawn_writer(part, vec![whole], None, progress);
    let mut pos = 0;
    let pumped = pump(response, 0, &mut pos, total, &tx, &ctx.limiter, &ctx.cancel).await;
    drop(tx);
    let end = writer.await.map_err(|e| TransferError::Disk(format!("disk writer stopped: {e}")))?;
    let written = end.written();

    let outcome = match (end.result, pumped) {
        (Err(e), _) => Err(e.into()),
        (Ok(()), Err(PumpError::Cancelled)) => Err(TransferError::Cancelled),
        (Ok(()), Err(PumpError::Network(e))) => Err(e),
        (Ok(()), Err(PumpError::WriterGone)) => {
            Err(TransferError::Disk("the disk writer stopped".into()))
        }
        (Ok(()), Ok(())) => match total {
            Some(total) if total != written => Err(TransferError::Network(format!(
                "connection ended after {written} of {total} bytes"
            ))),
            _ => Ok(()),
        },
    };

    let part = end.part;
    match outcome {
        Ok(()) => {
            // fsync and rename can take seconds on a large file; keep them off the runtime workers.
            blocking(move || match total {
                // Unknown length: size the file to what actually arrived.
                None => part.finish_with_len(written),
                Some(_) => part.finish(),
            })
            .await??;
            Ok(ctx.target.clone())
        }
        Err(e) => {
            if written == 0 && e != TransferError::Cancelled {
                // Its result is irrelevant to the error we return.
                let _ = blocking(move || part.discard()).await;
            }
            Err(e)
        }
    }
}
