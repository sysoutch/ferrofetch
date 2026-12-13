//! The download engine: transfers, rate limiting and (later) the queue.
//! Free of any UI framework so it can be tested against a local server.

pub mod constants;
pub mod error;
pub mod throttle;
pub mod transfer;

pub use error::TransferError;
pub use throttle::Limiter;
pub use transfer::{
    file_name_from_response, plan_chunks, run_download, sanitize_file_name, ChunkPlan,
    ChunkRange, DownloadRequest, ProgressSink, TransferState,
};
