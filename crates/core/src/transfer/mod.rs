//! Moving one file from a URL to disk.

mod chunks;
mod download;
mod filename;
mod part_file;
mod plan;
mod single;
mod state_file;
mod worker;
mod writer;

pub use download::{run_download, DownloadRequest, ProgressSink};
pub use filename::{file_name_from_response, sanitize_file_name};
pub use part_file::PartFile;
pub use plan::{plan_chunks, ChunkPlan, ChunkRange};
pub use state_file::TransferState;
