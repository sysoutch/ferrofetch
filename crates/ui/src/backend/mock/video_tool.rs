//! The mock's answers for the video tool (the shell's `pick_file` and the
//! `video_tool_*` commands). Nothing is found, started or downloaded: the answers are
//! fixed: `video_tool_get` reports a download the first time and "already up to date"
//! after, or the engine's checksum failure once after `failNextToolGet()`, and
//! `video_tool_installed` knows the downloaded copy once a get succeeded.

use ferrofetch_shared::{ToolInstall, ToolProgram};
use serde_json::Value;

use super::model::{arg, Model, Outcome};

/// What the file picker "chooses", and where yt-dlp is "found" on the PATH.
const PICKED_FILE: &str = "C:\\Tools\\yt-dlp.exe";
/// Where the mock "downloads" yt-dlp to (the data folder's tools folder).
const INSTALLED_PATH: &str = "C:\\Users\\Public\\Ferrofetch\\tools\\yt-dlp.exe";
/// The version the "tool" answers.
const MOCK_VERSION: &str = "2026.01.01 (mock)";
/// The engine's words for a download whose checksum does not match (`tools/install.rs`).
const CHECKSUM_MISMATCH: &str =
    "The downloaded file does not match its published checksum; it was not kept.";

fn json(value: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

impl Model {
    /// The answer to a video tool command, or `None` when `cmd` is none of them.
    pub(super) fn video_tool(&mut self, cmd: &str, args: &Value) -> Option<Outcome> {
        let answer = match cmd {
            "pick_file" => json(Some(PICKED_FILE)),
            "video_tool_detect" => arg::<ToolProgram>(args, "program").and_then(|program| {
                json(match program {
                    ToolProgram::YtDlp => Some(PICKED_FILE),
                    ToolProgram::Ffmpeg => None,
                })
            }),
            "video_tool_version" => {
                // As the engine: only the program in the settings, and only when on.
                let video = &self.settings.video;
                let runs = video.enabled && !video.tool_path.trim().is_empty();
                json(runs.then_some(MOCK_VERSION))
            }
            "video_tool_get" => self.get_tool(),
            // The "downloaded copy" is there once a get succeeded.
            "video_tool_installed" => json((self.tool_downloads > 0).then_some(INSTALLED_PATH)),
            _ => return None,
        };
        Some(answer.map(|value| (value, Vec::new())))
    }

    fn get_tool(&mut self) -> Result<Value, String> {
        if std::mem::take(&mut self.fail_next_tool_get) {
            return Err(CHECKSUM_MISMATCH.into());
        }
        // The first download puts the file there; later ones find it up to date.
        let updated = self.tool_downloads == 0;
        self.tool_downloads += 1;
        json(ToolInstall {
            path: INSTALLED_PATH.into(),
            updated,
        })
    }
}
