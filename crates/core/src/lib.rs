//! The download engine: transfers, rate limiting and (later) the queue.
//! Free of any UI framework so it can be tested against a local server.

pub mod constants;
pub mod error;
pub mod storage;
pub mod throttle;
pub mod transfer;

pub use error::TransferError;
pub use throttle::Limiter;
#[cfg(feature = "test-util")]
pub use transfer::fault;
pub use transfer::{
    checksum_from_headers, checksum_from_url, file_name_from_response, is_retryable,
    next_free_name, parse_checksum_file, plan_chunks, run_download, run_with_retries,
    sanitize_file_name, verify, ChunkPlan, ChunkRange, DownloadRequest, ExistsDecision,
    ProgressSink, RetryPolicy, TransferState,
};
