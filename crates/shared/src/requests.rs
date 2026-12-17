//! Commands the front end sends to the engine.

use crate::paths::PathStyle;
use serde::{Deserialize, Deserializer, Serialize};

use crate::ids::{LinkId, PackageId};
use crate::link::Priority;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Selection {
    pub packages: Vec<PackageId>,
    pub links: Vec<LinkId>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AddLinksRequest {
    /// Free text; the engine pulls the URLs out of it.
    pub text: String,
    pub save_to: Option<String>,
    pub package_name: Option<String>,
    pub archive_password: Option<String>,
    pub priority: Priority,
    pub auto_extract: Option<bool>,
    pub auto_start: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum MoveTarget {
    Top,
    Bottom,
    Up,
    Down,
    Before(PackageId),
    IntoPackage { package: PackageId, index: usize },
}

/// What the user chose for a paste (`AddLinksRequest`), kept with each of its links until
/// the link's first check and placement are done, so a paste cut off by a shutdown is
/// finished at the next start exactly as it would have been.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct IntakeChoices {
    /// Which paste the link came from; links of one paste share it.
    pub paste: u64,
    pub save_to: Option<String>,
    pub package_name: Option<String>,
    pub priority: Priority,
    pub auto_extract: Option<bool>,
    pub archive_password: Option<String>,
    pub auto_start: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum RemoveMode {
    ListOnly,
    WithFiles,
}

/// Distinguishes "leave unchanged" (absent) from "set to none" (null).
fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PackagePatch {
    pub id: PackageId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive_password: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_extract: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LinkPatch {
    pub id: LinkId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// Event the shell emits for every `EngineEvent`; the payload is the event as JSON.
pub const EVENT_ENGINE: &str = "engine";

/// Event the shell emits (no payload) when events were missed: the front end must
/// reload the snapshot, because its copy may be out of date.
pub const EVENT_RESYNC: &str = "engine-resync";

/// Event the shell emits with a `Countdown` while a when-finished Sleep or Shutdown waits
/// to be cancelled, and once more (`Countdown::NONE`) when the wait is over.
pub const EVENT_COUNTDOWN: &str = "countdown";

/// How long the user has to cancel a when-finished Sleep or Shutdown, in seconds.
pub const ON_FINISH_COUNTDOWN_SECS: u32 = 60;

/// The error `update_settings` answers with when the settings it was given are based on
/// an older `Settings::revision` than the engine's: nothing was changed, and the caller
/// should apply its edits again to the newest settings. Compared by equality.
pub const SETTINGS_CHANGED_MEANWHILE: &str =
    "The settings were changed meanwhile, so this change was not saved.";

/// What the `app_info` command returns.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub version: String,
    /// Where the list database and the settings file live.
    pub data_dir: String,
    /// The folder the licence texts and the third-party notices are installed in
    /// (`THIRD-PARTY.md`, `LICENSE-MIT`, `LICENSE-APACHE`), for the About page.
    pub notices_dir: String,
    /// How the system the engine runs on writes paths; the page checks typed folders
    /// against it (`set_page_path_style`).
    pub path_style: PathStyle,
}

/// A program the video downloads use, for `video_tool_detect`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ToolProgram {
    YtDlp,
    Ffmpeg,
}

/// What `video_tool_get` answers: where the tool is now. `updated == false`: the file
/// there already matched the release, so nothing was downloaded.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ToolInstall {
    pub path: String,
    pub updated: bool,
}

/// Every command the front end may invoke: one per public `Engine` method (same name,
/// same argument names) plus the shell's own. Sorted. The desktop shell checks that its
/// handler registers exactly these, so both sides stay in step.
pub const COMMAND_NAMES: &[&str] = &[
    "add_links",
    "answer_prompt",
    "app_info",
    "cancel_on_finish",
    "cancel_scan",
    "confirm",
    "copy_text",
    "download_anyway",
    "extract_now",
    "force_start",
    "merge_packages",
    "move_items",
    "open_file",
    "open_folder",
    "pick_file",
    "pick_folder",
    "recheck",
    "remove",
    "remove_login",
    "reset",
    "retry",
    "scan_deeper",
    "scan_page",
    "set_enabled",
    "set_login",
    "set_paused",
    "set_priority",
    "set_proxy_password",
    "snapshot",
    "sort_list",
    "split_to_new_package",
    "start",
    "stop",
    "stop_after_current",
    "stop_items",
    "update_link",
    "update_package",
    "update_settings",
    "video_tool_detect",
    "video_tool_get",
    "video_tool_installed",
    "video_tool_version",
];

#[cfg(test)]
mod command_name_tests {
    use super::{ToolInstall, ToolProgram, COMMAND_NAMES};

    #[test]
    fn command_names_are_sorted_and_unique() {
        assert!(COMMAND_NAMES.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn tool_requests_travel_as_json() {
        let program = serde_json::to_value(ToolProgram::YtDlp).unwrap();
        assert_eq!(program, serde_json::json!({ "type": "yt_dlp" }));
        assert_eq!(serde_json::from_value::<ToolProgram>(serde_json::json!({ "type": "ffmpeg" })).unwrap(), ToolProgram::Ffmpeg);
        let install = ToolInstall { path: "C:\\tools\\yt-dlp.exe".into(), updated: false };
        let back: ToolInstall = serde_json::from_value(serde_json::to_value(&install).unwrap()).unwrap();
        assert_eq!(back, install);
    }
}
