//! Getting the video tool: finding it (or ffmpeg) on the PATH, asking it for its
//! version, and downloading it from its published release, checked against the
//! release's own checksum list before anything is kept.
//!
//! Nothing here runs unless the shell asks; downloading never starts the program.

mod fetch;
mod install;
mod locate;
mod sums;
mod version;

pub use fetch::{HttpFetch, ReleaseFetch};
pub use install::install_tool;
pub use locate::{find_on_path, program_names, release_file_name};
pub use sums::sum_for;
pub use version::tool_version;

/// Where the latest release's files are; the file name is appended.
pub const TOOL_RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";
/// The release's list of SHA-256 sums, one `<hex>  <file name>` line per file.
pub const TOOL_SUMS_FILE: &str = "SHA2-256SUMS";
/// More than any release of the tool has been; a larger answer is not the tool.
pub const TOOL_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// More than the checksum list will ever be; a larger answer is not that list.
pub const SUMS_MAX_BYTES: u64 = 64 * 1024;
/// The tools' folder inside the data folder.
pub const TOOLS_FOLDER: &str = "tools";
/// Appended to the file name while the verified download is written, so the final name
/// only ever holds a complete, checked file.
pub const DOWNLOAD_SUFFIX: &str = ".download";
/// Longest `--version` may take before the program (and what it started) is ended.
pub const TOOL_VERSION_SECS: u64 = 15;
/// The version text is shown in the settings; a longer first line is cut.
pub const MAX_VERSION_CHARS: usize = 64;
