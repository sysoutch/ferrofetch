//! Everything the engine pushes to the front end.

use serde::{Deserialize, Serialize};

use crate::ids::{LinkId, PackageId};
use crate::link::LinkInfo;
use crate::package::{ListKind, PackageInfo};
use crate::settings::{OnFinish, Settings};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Stopped,
    Running,
    Paused,
    StoppingAfterCurrent,
}

/// Cheap per-tick update so progress does not resend whole links.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProgressTick {
    pub id: LinkId,
    pub bytes_loaded: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub connections: u8,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PromptKind {
    FileExists { path: String },
    ArchivePassword { archive: String },
    Plugin { text: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UserPrompt {
    pub id: u64,
    pub kind: PromptKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PromptAnswer {
    Overwrite,
    Skip,
    Rename,
    Password(String),
    Text(String),
    Cancel,
}

/// Something worth a desktop notification.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Notice {
    PackageFinished { name: String },
    PackageFailed { name: String, reason: String },
    AllFinished,
    /// Something the user asked for could not be done; `text` says what and why.
    Warning { text: String },
    /// A deep scan has ended; `text` says how many pages were read and files found.
    /// `complete`: it read every page it took on, with no limit, stop or failure.
    ScanFinished { text: String, complete: bool },
}

/// What the shell sends with `EVENT_COUNTDOWN`, once a second while the when-finished
/// action (`Sleep` or `Shutdown`) waits for the user to cancel it. `action: Nothing` means
/// there is no countdown (any more): it was cancelled, or its action is under way.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Countdown {
    pub action: OnFinish,
    pub seconds_left: u32,
}

impl Countdown {
    /// The message that closes the dialog.
    pub const NONE: Countdown = Countdown {
        action: OnFinish::Nothing,
        seconds_left: 0,
    };

    /// Whether a dialog should be showing for this message.
    pub fn is_running(&self) -> bool {
        self.action != OnFinish::Nothing
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum EngineEvent {
    PackagesUpserted(Vec<PackageInfo>),
    LinksUpserted(Vec<LinkInfo>),
    Removed {
        packages: Vec<PackageId>,
        links: Vec<LinkId>,
    },
    Reordered {
        list: ListKind,
        packages: Vec<PackageId>,
    },
    Progress(Vec<ProgressTick>),
    RunStateChanged(RunState),
    /// Boxed only to keep every event small in memory; on the wire it is the plain
    /// settings object (serde treats the box as transparent).
    SettingsChanged(Box<Settings>),
    Prompt(UserPrompt),
    PromptClosed(u64),
    Notice(Notice),
    /// The system's password store became unreachable, or reachable again (see
    /// `Snapshot::secret_store_available`).
    SecretStoreChanged { available: bool },
}

/// Full state sent once when the front end connects.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub packages: Vec<PackageInfo>,
    pub links: Vec<LinkInfo>,
    pub run_state: RunState,
    pub settings: Settings,
    /// Problems found while opening (unreadable settings, list rows that could not be
    /// loaded), one line each. Sent here because events before the UI subscribes are lost.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Questions still waiting for an answer, oldest first. A window that loads the
    /// snapshot (at start or after missing events) shows them even if it never saw
    /// their `Prompt` event, and drops any it holds that are no longer open.
    #[serde(default)]
    pub prompts: Vec<UserPrompt>,
    /// Whether the system's password store answered when the engine last read from it.
    /// `false`: saved logins and proxy passwords are not used and none can be saved; the
    /// settings pages say so.
    #[serde(default = "available")]
    pub secret_store_available: bool,
}

/// A snapshot from before the field existed says nothing against the store.
fn available() -> bool {
    true
}

#[cfg(test)]
mod countdown_tests {
    use super::*;

    #[test]
    fn a_countdown_travels_as_action_and_seconds_and_nothing_closes_it() {
        let running = Countdown {
            action: OnFinish::Sleep,
            seconds_left: 60,
        };
        let json = serde_json::to_value(running).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "action": { "type": "sleep" }, "seconds_left": 60 })
        );
        assert_eq!(serde_json::from_value::<Countdown>(json).unwrap(), running);
        assert!(running.is_running());
        assert!(!Countdown::NONE.is_running());
    }
}
