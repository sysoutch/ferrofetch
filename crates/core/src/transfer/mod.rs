//! Moving one file from a URL to disk, by HTTP or by running the video tool.

mod checksum;
mod chunks;
mod download;
mod exists;
#[cfg(feature = "test-util")]
pub mod fault;
mod filename;
mod part_file;
mod plan;
mod retry;
mod single;
mod state_file;
pub mod tool;
mod worker;
mod writer;

pub use checksum::{checksum_from_headers, checksum_from_url, is_checksum_file, parse_checksum_file, verify};
pub use download::{run_download, DownloadRequest, ProgressSink};
pub use exists::{next_free_name, ExistsDecision};
pub use filename::{file_name_from_response, sanitize_file_name};
pub use part_file::{part_path_for, PartFile};
pub use plan::{plan_chunks, ChunkPlan, ChunkRange};
pub use retry::{is_retryable, run_with_retries, RetryPolicy};
pub use state_file::{state_path_for, TransferState};
