//! The network side of a transfer: building requests, checking range answers, and the
//! per-chunk worker that streams one byte range into the disk writer.

use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_shared::links::strip_url_credentials;
use futures::StreamExt;
use reqwest::header::{CONTENT_RANGE, IF_RANGE, RANGE};
use reqwest::{Response, StatusCode};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::plan::ChunkRange;
use super::writer::Piece;
use crate::constants::{CHUNK_RETRIES, CHUNK_RETRY_PAUSE_MS, READ_BLOCK};
use crate::error::TransferError;
use crate::throttle::Limiter;

/// Everything needed to ask the server for the file again: every connection of one
/// download sends the same URL, headers and login.
#[derive(Clone)]
pub(crate) struct Source {
    pub client: reqwest::Client,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub basic_auth: Option<(String, String)>,
    /// What identifies the file the bytes on disk came from (see `validator_of`). Sent
    /// as `If-Range` with every ranged request once set, so the server sends a range
    /// only while it still has that very file, and the whole file otherwise.
    pub validator: Option<String>,
}

/// Start of a weak entity tag. `If-Range` compares strongly, so a weak tag never
/// matches there and must not be sent.
const WEAK_ETAG_PREFIX: &str = "W/";

/// The validator later ranged requests are made conditional on: the `ETag` if it is a
/// strong one, else the `Last-Modified` date, else none (then requests stay
/// unconditional, as a server without validators leaves no other choice).
pub(crate) fn validator_of(etag: Option<&str>, last_modified: Option<&str>) -> Option<String> {
    etag.filter(|tag| !tag.trim_start().starts_with(WEAK_ETAG_PREFIX))
        .or(last_modified)
        .map(str::to_string)
}

impl Source {
    /// GET, optionally for bytes `from..=to` (`to == None` means "to the end").
    pub async fn get(
        &self,
        range: Option<(u64, Option<u64>)>,
        cancel: &CancellationToken,
    ) -> Result<Response, TransferError> {
        let mut builder = self.client.get(self.url.clone());
        for (name, value) in &self.headers {
            builder = builder.header(name, value);
        }
        if let Some((user, pass)) = &self.basic_auth {
            builder = builder.basic_auth(user, Some(pass));
        }
        if let Some((from, to)) = range {
            let to = to.map(|t| t.to_string()).unwrap_or_default();
            builder = builder.header(RANGE, format!("bytes={from}-{to}"));
            if let Some(validator) = &self.validator {
                builder = builder.header(IF_RANGE, validator);
            }
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(TransferError::Cancelled),
            r = builder.send() => r.map_err(|e| network_error(&e)),
        }
    }
}

/// Reqwest's own `Display` hides the cause ("error sending request"); join the chain.
pub(crate) fn network_error(e: &reqwest::Error) -> TransferError {
    TransferError::Network(network_error_text(e))
}

/// The error and its causes as one sentence. It names the URL; a login inside that URL
/// (as typed in a link, or sent back by a server in a redirect) is taken out, since
/// this text becomes a failure reason and a notification.
pub(crate) fn network_error_text(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    strip_url_credentials(&text)
}

/// A parsed `Content-Range: bytes first-last/total` (`total` is `None` for `*`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ContentRange {
    pub first: u64,
    pub last: u64,
    pub total: Option<u64>,
}

pub(crate) fn parse_content_range(value: &str) -> Option<ContentRange> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (span, total) = rest.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let first: u64 = first.trim().parse().ok()?;
    let last: u64 = last.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };
    let fits = total.is_none_or(|t| last < t);
    (first <= last && fits).then_some(ContentRange { first, last, total })
}

/// The answer's range, if it is a `206` whose `Content-Range` starts exactly at `from`.
/// Anything else means the server did not do what was asked, and writing its bytes at
/// `from` would corrupt the file.
pub(crate) fn partial_range(response: &Response, from: u64) -> Option<ContentRange> {
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return None;
    }
    let header = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    parse_content_range(header).filter(|r| r.first == from)
}

/// Why streaming a response stopped early.
pub(crate) enum PumpError {
    Cancelled,
    Network(TransferError),
    /// The disk writer stopped (it failed); its own error is the one to report.
    WriterGone,
}

/// Streams `response` into the writer as chunk `chunk`, advancing `pos` per piece sent.
/// Stops after `limit` bytes when given (bytes past it belong to another chunk), or at the
/// end of the body. The caller decides whether stopping where it did is complete.
pub(crate) async fn pump(
    response: Response,
    chunk: usize,
    pos: &mut u64,
    mut limit: Option<u64>,
    tx: &mpsc::Sender<Piece>,
    limiter: &Limiter,
    cancel: &CancellationToken,
) -> Result<(), PumpError> {
    let mut stream = response.bytes_stream();
    loop {
        if limit == Some(0) {
            return Ok(());
        }
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(PumpError::Cancelled),
            n = stream.next() => n,
        };
        let mut data = match next {
            None => return Ok(()),
            Some(Err(e)) => return Err(PumpError::Network(network_error(&e))),
            Some(Ok(d)) => d,
        };
        if let Some(left) = limit {
            data.truncate(usize::try_from(left).unwrap_or(usize::MAX));
        }
        if data.is_empty() {
            continue;
        }
        // Split into blocks so the limiter is charged per block: one big network chunk
        // must not slip past a pause or a low limit in a single gulp.
        while !data.is_empty() {
            let piece = data.split_to(data.len().min(READ_BLOCK));
            let n = piece.len() as u64;
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(PumpError::Cancelled),
                _ = limiter.take(piece.len()) => {}
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(PumpError::Cancelled),
                sent = tx.send(Piece { chunk, data: piece }) => sent.map_err(|_| PumpError::WriterGone)?,
            }
            *pos += n;
            if let Some(left) = limit.as_mut() {
                *left -= n;
            }
        }
    }
}

/// How a chunk worker ended, other than finishing its range.
#[derive(Debug)]
pub(crate) enum ChunkFailure {
    /// Out of attempts, cancelled, or the writer stopped.
    Failed(TransferError),
    /// The server stopped honouring ranges for this file; the download must restart
    /// on one plain connection.
    RangeRefused,
    /// The server answered a conditional range with the whole file: it no longer has
    /// the file the bytes on disk came from. The download must restart from zero.
    Changed,
}

/// Downloads what is missing of one chunk, reconnecting from where it stopped.
pub(crate) struct ChunkWorker {
    pub source: Source,
    pub index: usize,
    pub range: ChunkRange,
    /// Expected `Content-Range` total; a different one means a different file.
    pub total: u64,
    /// An already-checked response starting at this chunk's next offset (the probe's),
    /// used as the first attempt so no request is wasted.
    pub first: Option<Response>,
    pub tx: mpsc::Sender<Piece>,
    pub limiter: Arc<Limiter>,
    pub cancel: CancellationToken,
}

/// One attempt's failure that may be retried.
enum Attempt {
    Retry(TransferError),
    Stop(ChunkFailure),
}

impl ChunkWorker {
    pub async fn run(mut self) -> Result<(), ChunkFailure> {
        let mut pos = self.range.next_offset();
        let mut stalled = 0;
        loop {
            let before = pos;
            let error = match self.attempt(&mut pos).await {
                Ok(()) => return Ok(()),
                Err(Attempt::Stop(f)) => return Err(f),
                Err(Attempt::Retry(e)) => e,
            };
            // Only attempts that moved nothing count: real links drop long responses again
            // and again, and a huge chunk must survive any number of drops while it advances.
            // Every attempt is finite, so a worker that keeps progressing always finishes.
            if pos > before {
                stalled = 0;
            } else {
                stalled += 1;
            }
            if stalled >= CHUNK_RETRIES {
                return Err(ChunkFailure::Failed(error));
            }
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(ChunkFailure::Failed(TransferError::Cancelled)),
                _ = tokio::time::sleep(Duration::from_millis(CHUNK_RETRY_PAUSE_MS)) => {}
            }
        }
    }

    async fn attempt(&mut self, pos: &mut u64) -> Result<(), Attempt> {
        let end = self.range.end;
        let response = match self.first.take() {
            Some(r) => r,
            None => self.request(*pos).await?,
        };
        let limit = end + 1 - *pos;
        match pump(response, self.index, pos, Some(limit), &self.tx, &self.limiter, &self.cancel)
            .await
        {
            Ok(()) if *pos > end => Ok(()),
            Ok(()) => Err(Attempt::Retry(TransferError::Network(format!(
                "connection ended at byte {pos} inside a range ending at {end}"
            )))),
            Err(PumpError::Cancelled) => Err(Attempt::Stop(ChunkFailure::Failed(TransferError::Cancelled))),
            Err(PumpError::WriterGone) => Err(Attempt::Stop(ChunkFailure::Failed(
                TransferError::Disk("the disk writer stopped".into()),
            ))),
            Err(PumpError::Network(e)) => Err(Attempt::Retry(e)),
        }
    }

    /// Asks for `from..=end` and checks the answer before a single byte is written.
    async fn request(&self, from: u64) -> Result<Response, Attempt> {
        let response = match self.source.get(Some((from, Some(self.range.end))), &self.cancel).await {
            Ok(r) => r,
            Err(TransferError::Cancelled) => {
                return Err(Attempt::Stop(ChunkFailure::Failed(TransferError::Cancelled)))
            }
            Err(e) => return Err(Attempt::Retry(e)),
        };
        let status = response.status();
        if status.is_success() || status == StatusCode::RANGE_NOT_SATISFIABLE {
            // A 2xx that is not a matching 206 ignores or misplaces the range; a 416 means
            // the file shrank. Either way these bytes cannot go at `from`.
            return match partial_range(&response, from) {
                Some(r) if r.total == Some(self.total) => Ok(response),
                // A whole-file answer to a request that carried `If-Range`: the
                // validator no longer holds, so this is another file.
                None if status == StatusCode::OK && self.source.validator.is_some() => {
                    Err(Attempt::Stop(ChunkFailure::Changed))
                }
                _ => Err(Attempt::Stop(ChunkFailure::RangeRefused)),
            };
        }
        Err(Attempt::Retry(TransferError::Http(status.as_u16())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_validator_is_a_strong_etag_or_else_the_date() {
        let date = "Mon, 01 Jan 2024 00:00:00 GMT";
        assert_eq!(validator_of(Some("\"v1\""), Some(date)).as_deref(), Some("\"v1\""));
        assert_eq!(validator_of(Some("W/\"v1\""), Some(date)).as_deref(), Some(date));
        assert_eq!(validator_of(None, Some(date)).as_deref(), Some(date));
        assert_eq!(validator_of(Some("W/\"v1\""), None), None);
        assert_eq!(validator_of(None, None), None);
    }

    #[test]
    fn parses_content_range() {
        let r = |first, last, total| Some(ContentRange { first, last, total });
        assert_eq!(parse_content_range("bytes 0-0/100"), r(0, 0, Some(100)));
        assert_eq!(parse_content_range(" bytes 10-99/100 "), r(10, 99, Some(100)));
        assert_eq!(parse_content_range("bytes 5-9/*"), r(5, 9, None));
        assert_eq!(parse_content_range("bytes 1-0/100"), None, "first after last");
        assert_eq!(parse_content_range("bytes 0-100/100"), None, "last past the end");
        assert_eq!(parse_content_range("bytes */100"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
        assert_eq!(parse_content_range("bytes a-b/c"), None);
    }
}
