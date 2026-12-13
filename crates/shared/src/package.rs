//! Packages group links that are saved and extracted together.

use serde::{Deserialize, Serialize};

use crate::ids::{LinkId, PackageId};
use crate::link::Priority;

/// Which list a package lives in.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ListKind {
    Grabber,
    Downloads,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ExtractState {
    #[default]
    Idle,
    Extracting {
        percent: u8,
    },
    Done,
    Failed {
        reason: String,
    },
    NeedsPassword {
        prompt_id: u64,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PackageInfo {
    pub id: PackageId,
    pub list: ListKind,
    pub name: String,
    pub save_to: String,
    pub comment: String,
    pub priority: Priority,
    pub archive_password: Option<String>,
    pub auto_extract: bool,
    pub extract_state: ExtractState,
    /// In display order.
    pub links: Vec<LinkId>,
    /// Unix seconds.
    pub added_at: i64,
}
