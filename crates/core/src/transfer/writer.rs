//! The one thread that writes a download's bytes to disk and records what is there.
//!
//! Why one dedicated writer fed by a bounded channel, rather than `spawn_blocking` per write:
//! - back-pressure: the channel holds `WRITE_QUEUE_DEPTH` pieces; when the disk falls behind,
//!   network readers wait in `send` instead of buffering without limit;
//! - one owner of progress: the writer alone knows which bytes reached the file, so the
//!   state file and the progress sink can only ever count written bytes;
//! - order for free: each chunk's pieces come from one worker through a FIFO channel, so
//!   the writer places them at `start + done` and every chunk stays contiguous by construction.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::download::ProgressSink;
use super::part_file::PartFile;
use super::plan::ChunkRange;
use super::state_file::{self, TransferState};
use crate::constants::{STATE_FLUSH_MS, WRITE_QUEUE_DEPTH};

/// Received bytes for chunk number `chunk`, to be appended after what it already has.
pub(crate) struct Piece {
    pub chunk: usize,
    pub data: Bytes,
}

/// Turns "bytes on disk" into `ProgressSink::add` calls, never reporting a byte twice.
/// Survives a fallback restart: bytes rewritten from zero are only reported once the new
/// attempt gets past what the old one already reported.
pub(crate) struct Progress {
    pub sink: Arc<dyn ProgressSink>,
    reported: u64,
}

impl Progress {
    pub fn new(sink: Arc<dyn ProgressSink>) -> Self {
        Progress { sink, reported: 0 }
    }

    pub fn advance_to(&mut self, on_disk: u64) {
        if on_disk > self.reported {
            self.sink.add(on_disk - self.reported);
            self.reported = on_disk;
        }
    }
}

/// What the writer hands back once every sender is gone.
pub(crate) struct WriterEnd {
    pub part: PartFile,
    pub chunks: Vec<ChunkRange>,
    pub progress: Progress,
    /// The first write error; the writer stops at it, which makes every sender fail.
    pub result: io::Result<()>,
}

impl WriterEnd {
    pub fn written(&self) -> u64 {
        self.chunks.iter().map(|c| c.done).sum()
    }
}

/// The resumable path keeps a state file; the single-connection path does not.
pub(crate) struct Persist {
    pub target: PathBuf,
    /// Identity of the transfer; its `chunks` are refreshed on every flush.
    pub state: TransferState,
}

pub(crate) fn spawn_writer(
    part: PartFile,
    chunks: Vec<ChunkRange>,
    persist: Option<Persist>,
    progress: Progress,
) -> (mpsc::Sender<Piece>, JoinHandle<WriterEnd>) {
    let (tx, rx) = mpsc::channel(WRITE_QUEUE_DEPTH);
    let handle =
        tokio::task::spawn_blocking(move || write_loop(rx, part, chunks, persist, progress));
    (tx, handle)
}

fn write_loop(
    mut rx: mpsc::Receiver<Piece>,
    part: PartFile,
    mut chunks: Vec<ChunkRange>,
    mut persist: Option<Persist>,
    mut progress: Progress,
) -> WriterEnd {
    let flush_every = Duration::from_millis(STATE_FLUSH_MS);
    let mut written: u64 = chunks.iter().map(|c| c.done).sum();
    let mut last_flush = Instant::now();
    let mut result = Ok(());

    while let Some(piece) = rx.blocking_recv() {
        let chunk = &mut chunks[piece.chunk];
        // Workers never send past a chunk's end; clip anyway so a bug cannot overwrite a neighbour.
        let len = piece.data.len().min(usize::try_from(chunk.remaining()).unwrap_or(usize::MAX));
        if let Err(e) = part.write_at(chunk.next_offset(), &piece.data[..len]) {
            result = Err(e);
            break;
        }
        chunk.done += len as u64;
        written += len as u64;
        progress.advance_to(written);
        if let Some(p) = persist.as_mut() {
            if last_flush.elapsed() >= flush_every {
                flush(&part, p, &chunks);
                last_flush = Instant::now();
            }
        }
    }
    // Closing the channel makes any worker still sending fail at once instead of hanging.
    drop(rx);
    // Stopped for any reason: record exactly what is on disk, so a resume continues from there.
    if let Some(p) = persist.as_mut() {
        flush(&part, p, &chunks);
    }
    WriterEnd { part, chunks, progress, result }
}

/// Saves progress. A failed save is not fatal to the transfer: the older state on disk
/// still only claims bytes that are there, so the worst case is re-fetching some data.
fn flush(part: &PartFile, persist: &mut Persist, chunks: &[ChunkRange]) {
    persist.state.chunks = chunks.to_vec();
    if part.sync().is_ok() {
        let _ = state_file::save(&persist.target, &persist.state);
    }
}
