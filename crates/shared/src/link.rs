//! A single downloadable link and everything the UI shows about it.

use serde::{Deserialize, Serialize};

use crate::ids::{LinkId, PackageId};
use crate::requests::IntakeChoices;

/// Declaration order is the sort order: `Highest` compares greatest.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Priority {
    Lowest,
    Lower,
    #[default]
    Default,
    Higher,
    Highest,
}

/// Result of the online check.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Availability {
    #[default]
    Unknown,
    Online,
    Offline,
    WebPage,
    Unsupported,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum LinkState {
    #[default]
    Queued,
    Checking,
    Downloading,
    Waiting {
        seconds_left: u32,
    },
    NeedsInput {
        prompt_id: u64,
    },
    Finished,
    Failed {
        reason: String,
    },
    Skipped {
        reason: String,
    },
    Offline,
    Stopped,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ChecksumKind {
    Crc32,
    Md5,
    Sha1,
    Sha256,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Checksum {
    pub kind: ChecksumKind,
    /// Lower-case hex digest.
    pub hex: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LinkInfo {
    pub id: LinkId,
    pub package_id: PackageId,
    pub url: String,
    pub name: String,
    pub host: String,
    /// `None` until the check learns the size.
    pub size: Option<u64>,
    pub state: LinkState,
    pub availability: Availability,
    pub enabled: bool,
    pub priority: Priority,
    /// `None` until a probe has shown whether ranges are supported.
    pub resumable: Option<bool>,
    pub checksum: Option<Checksum>,
    pub bytes_loaded: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub connections: u8,
    /// Unix seconds.
    pub added_at: i64,
    /// Unix seconds: when the link's file was completed. Kept when that file later fails
    /// a checksum (the link is then `Failed`, the file still its own) until a new
    /// download replaces the file or a reset deletes it.
    pub finished_at: Option<i64>,
    pub comment: String,
    /// Engine bookkeeping: this link has not finished its first check and placement;
    /// these are the choices of the paste it came from. `None` from then on.
    #[serde(default)]
    pub pending_intake: Option<IntakeChoices>,
    /// While a deep scan of this web page link runs (the link is then `Checking`): how
    /// far it is. `None` otherwise; never stored, as no scan outlives the engine.
    #[serde(default)]
    pub scan_progress: Option<ScanProgress>,
}

/// How far a deep scan of a page has come.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Pages whose links were read, the given page included.
    pub pages_read: u32,
    /// Pages taken on and not read yet.
    pub pages_waiting: u32,
    /// New file links found so far.
    pub files_found: u32,
}
