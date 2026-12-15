//! The download engine: transfers, rate limiting, the queue and the `Engine` handle.
//! Free of any UI framework so it can be tested against a local server.

pub mod constants;
pub mod engine;
pub mod error;
mod events;
pub mod extract;
pub mod links;
pub mod plugins;
pub mod packaging;
mod queue;
pub mod storage;
pub mod throttle;
pub mod tools;
pub mod transfer;

pub use engine::{Engine, EngineConfig};
pub use error::{EngineError, TransferError};
pub use throttle::Limiter;
#[cfg(feature = "test-util")]
pub use transfer::fault;
pub use transfer::{
    checksum_from_headers, checksum_from_url, file_name_from_response, is_retryable,
    next_free_name, parse_checksum_file, plan_chunks, run_download, run_with_retries,
    sanitize_file_name, verify, ChunkPlan, ChunkRange, DownloadRequest, ExistsDecision,
    ProgressSink, RetryPolicy, TransferState,
};
