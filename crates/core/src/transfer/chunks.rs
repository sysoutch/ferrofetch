//! The chunk coordinator: one worker per unfinished chunk, all feeding one disk writer,
//! and the verdict once every worker and the writer have stopped.

use reqwest::Response;
use tokio::task::JoinSet;

use super::download::Context;
use super::part_file::PartFile;
use super::plan::ChunkRange;
use super::state_file::TransferState;
use super::worker::{validator_of, ChunkFailure, ChunkWorker, Source};
use super::writer::{spawn_writer, Persist, Progress};
use crate::error::TransferError;

pub(super) enum ChunksEnd {
    Finished(PartFile),
    Failed { part: PartFile, error: TransferError, written: u64 },
    /// A worker got an answer that ignores or misplaces its range.
    Fallback { part: PartFile, progress: Progress },
    /// A worker learned that the server now has another file under this address.
    Changed { part: PartFile, progress: Progress },
}

/// Runs one worker per unfinished chunk and waits for all of them. The first real failure
/// (or a refused range) stops the siblings; nothing returns before every worker and the
/// writer have stopped, so no stray task can touch the files afterwards.
pub(super) async fn run_chunks(
    ctx: &Context,
    state: TransferState,
    part: PartFile,
    probe: ((u64, u64), Response),
    progress: Progress,
) -> Result<ChunksEnd, TransferError> {
    let sink = progress.sink.clone();
    let workers_cancel = ctx.cancel.child_token();
    let total = state.total.unwrap_or(0);
    // Every request a worker makes itself is for the rest of the file whose first
    // answer was the probe's: conditional on that file still being there.
    let source = Source {
        validator: validator_of(state.etag.as_deref(), state.last_modified.as_deref()),
        ..ctx.source.clone()
    };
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
                source: source.clone(),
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
    let mut changed = false;
    while let Some(joined) = workers.join_next().await {
        live -= 1;
        sink.set_connections(connections(live));
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(ChunkFailure::RangeRefused)) => {
                refused = true;
                workers_cancel.cancel();
            }
            Ok(Err(ChunkFailure::Changed)) => {
                changed = true;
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
    // Before `refused`: once the file is another one, what the other workers were told
    // about ranges no longer matters.
    if changed {
        return Ok(ChunksEnd::Changed { part: end.part, progress: end.progress });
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
