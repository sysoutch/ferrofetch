//! The single-connection path: one plain GET from byte 0, no state file, no resume.

use std::path::PathBuf;

use reqwest::Response;

use super::checksum::verify_part;
use super::download::{blocking, Context};
use super::part_file::PartFile;
use super::plan::ChunkRange;
use super::state_file;
use super::worker::{pump, PumpError};
use super::writer::{spawn_writer, Progress};
use crate::error::TransferError;

/// One plain connection from byte 0, no state file and no resume: for servers without
/// usable ranges or without a known size. `response` is used when the probe already is
/// such an answer; otherwise a plain GET is sent.
pub(super) async fn run_single(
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
            let part = verify_part(part, &ctx.target, ctx.expected.as_ref()).await?;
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
