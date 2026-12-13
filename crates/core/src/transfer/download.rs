//! Single-connection download: one GET, streamed into a `.part` file, then renamed.

use std::error::Error as _;
use std::path::PathBuf;
use std::sync::Arc;

use ferrofetch_shared::Checksum;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::part_file::PartFile;
use crate::error::TransferError;
use crate::throttle::Limiter;

pub struct DownloadRequest {
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub target: PathBuf,
    /// Carried for the chunked path; a single connection is used for now.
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

/// Reqwest's own `Display` hides the cause ("error sending request"); join the chain.
fn network_error(e: &reqwest::Error) -> TransferError {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    TransferError::Network(text)
}

/// Downloads `req.url` into `req.target` and returns the final path.
/// On cancel or a mid-transfer failure the `.part` file stays for a later resume;
/// after any other failure with nothing written it is removed so no empty leftovers pile up.
pub async fn run_download(
    client: &reqwest::Client,
    req: DownloadRequest,
    sink: Arc<dyn ProgressSink>,
    limiter: Arc<Limiter>,
    cancel: CancellationToken,
) -> Result<PathBuf, TransferError> {
    let mut builder = client.get(req.url.clone());
    for (name, value) in &req.headers {
        builder = builder.header(name, value);
    }
    if let Some((user, pass)) = &req.basic_auth {
        builder = builder.basic_auth(user, Some(pass));
    }

    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        r = builder.send() => r.map_err(|e| network_error(&e))?,
    };
    let status = response.status();
    if !status.is_success() {
        return Err(TransferError::Http(status.as_u16()));
    }

    let total = response.content_length();
    sink.set_total(total);
    sink.set_connections(1);

    let part = PartFile::create(&req.target, total)?;
    let mut stream = response.bytes_stream();
    let mut written: u64 = 0;

    let outcome: Result<(), TransferError> = loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => break Err(TransferError::Cancelled),
            n = stream.next() => n,
        };
        let chunk = match next {
            None => break Ok(()),
            Some(Err(e)) => break Err(network_error(&e)),
            Some(Ok(c)) => c,
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break Err(TransferError::Cancelled),
            _ = limiter.take(chunk.len()) => {}
        }
        // Small buffered writes into the OS cache; cheap enough to do inline.
        if let Err(e) = part.write_at(written, &chunk) {
            break Err(e.into());
        }
        written += chunk.len() as u64;
        sink.add(chunk.len() as u64);
    };

    match outcome {
        Ok(()) => {
            if let Some(total) = total.filter(|t| *t != written) {
                return Err(TransferError::Network(format!(
                    "connection ended after {written} of {total} bytes"
                )));
            }
            // fsync and rename can take seconds on a large file; keep them off the runtime workers.
            let unknown_length = total.is_none();
            tokio::task::spawn_blocking(move || {
                if unknown_length {
                    // Unknown length: size the file to what actually arrived.
                    part.finish_with_len(written)
                } else {
                    part.finish()
                }
            })
            .await
            .map_err(|e| TransferError::Disk(e.to_string()))??;
            Ok(req.target)
        }
        Err(e) => {
            if written == 0 && e != TransferError::Cancelled {
                // Removal is a blocking call too; its result is irrelevant to the error we return.
                let _ = tokio::task::spawn_blocking(move || part.discard()).await;
            }
            Err(e)
        }
    }
}
