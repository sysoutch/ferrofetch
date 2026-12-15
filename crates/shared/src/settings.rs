//! User settings. Every struct tolerates missing fields so old files keep loading.

use serde::{Deserialize, Serialize};

use crate::rules::{FilterRule, PackagizerRule};

mod keys;
mod proxies;
mod validate;

pub use keys::{all_keys, choices, key_value, set_key, SettingEntry};
pub use proxies::{
    edit_proxy, next_proxy_id, proxy_address, stale_proxy_passwords, ProxyAddress, MAX_PROXY_ID,
};
pub use validate::{
    check_program_path, check_proxy_host, check_proxy_port, check_setting,
    check_subtitle_language, check_video_host, normalize_settings, Bounds, SettingProblem,
    CHECK_PARALLEL_BOUNDS, CHECK_PER_HOST_BOUNDS, MAX_CHUNKS_BOUNDS, MAX_DOWNLOADS_BOUNDS,
    MAX_PER_HOST_BOUNDS, MAX_RETRIES_BOUNDS, MAX_SUBTITLE_LANGUAGES, MAX_USER_AGENT_CHARS,
    MAX_VIDEO_HOSTS, SPEED_LIMIT_BOUNDS, TIMEOUT_BOUNDS,
};

/// The settings revision every run of the engine starts with.
pub const FIRST_REVISION: u64 = 0;

/// The revision after one more change to settings at `revision`. Checked: a counter
/// that could not go up starts over instead of overflowing (out of reach in practice,
/// since it starts at `FIRST_REVISION` each run).
pub fn next_revision(revision: u64) -> u64 {
    revision.checked_add(1).unwrap_or(FIRST_REVISION)
}

const DEFAULT_MAX_DOWNLOADS: u32 = 3;
const DEFAULT_MAX_PER_HOST: u32 = 2;
const DEFAULT_MAX_CHUNKS: u32 = 4;
const DEFAULT_MAX_RETRIES: u32 = 5;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_READ_TIMEOUT_SECS: u64 = 60;
const DEFAULT_CHECK_PARALLEL: u32 = 4;
const DEFAULT_CHECK_PER_HOST: u32 = 1;

/// The user agent a fresh install sends; also what an unusable one is replaced with.
pub fn default_user_agent() -> String {
    format!("Ferrofetch/{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FileExistsPolicy {
    #[default]
    Ask,
    Overwrite,
    Skip,
    Rename,
}

impl FileExistsPolicy {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [FileExistsPolicy; 4] = [
        FileExistsPolicy::Ask,
        FileExistsPolicy::Overwrite,
        FileExistsPolicy::Skip,
        FileExistsPolicy::Rename,
    ];
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum OnFinish {
    #[default]
    Nothing,
    Quit,
    Sleep,
    Shutdown,
}

impl OnFinish {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [OnFinish; 4] = [
        OnFinish::Nothing,
        OnFinish::Quit,
        OnFinish::Sleep,
        OnFinish::Shutdown,
    ];
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ProxyKind {
    #[default]
    Http,
    Socks5,
}

impl ProxyKind {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [ProxyKind; 2] = [ProxyKind::Http, ProxyKind::Socks5];
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ProxyEntry {
    /// Tells entries apart while the list is edited (moves, removals, edits that are
    /// applied again on newer settings). Distinct and non-zero once the settings have
    /// been through `normalize_settings`; older files have none and get one there.
    pub id: u64,
    pub enabled: bool,
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ExtractTarget {
    #[default]
    SameFolder,
    SubfolderPerArchive,
}

impl ExtractTarget {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [ExtractTarget; 2] = [
        ExtractTarget::SameFolder,
        ExtractTarget::SubfolderPerArchive,
    ];
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
    #[default]
    System,
}

impl Theme {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::System];
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Language {
    #[default]
    En,
    De,
}

impl Language {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [Language; 2] = [Language::En, Language::De];
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
}

impl Density {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [Density; 2] = [Density::Compact, Density::Comfortable];
}

/// The best quality yt-dlp is asked for when picking a video's stream.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum VideoQuality {
    #[default]
    Best,
    // Spelled out: snake_case alone would write "up_to1080".
    #[serde(rename = "up_to_1080")]
    UpTo1080,
    #[serde(rename = "up_to_720")]
    UpTo720,
}

impl VideoQuality {
    /// Every choice, in the order the settings pages offer them.
    pub const ALL: [VideoQuality; 3] = [
        VideoQuality::Best,
        VideoQuality::UpTo1080,
        VideoQuality::UpTo720,
    ];
}

/// Which parts of a video page are fetched; each part is its own link.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct VideoParts {
    pub video: bool,
    pub audio: bool,
    pub subtitles: bool,
    pub thumbnail: bool,
    pub description: bool,
}

impl Default for VideoParts {
    fn default() -> Self {
        Self {
            video: true,
            audio: false,
            subtitles: false,
            thumbnail: false,
            description: false,
        }
    }
}

/// The sites a fresh install treats as video pages.
pub const DEFAULT_VIDEO_HOSTS: &[&str] =
    &["youtube.com", "youtu.be", "vimeo.com", "dailymotion.com"];

/// The subtitle language a fresh install asks for.
const DEFAULT_SUBTITLE_LANGUAGE: &str = "en";

/// Video sites, through an external tool the user installs (yt-dlp). Off by default:
/// nothing runs the tool unless `enabled`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct VideoSettings {
    pub enabled: bool,
    /// Full path of the tool; empty until set (or downloaded).
    pub tool_path: String,
    /// Full path of ffmpeg, for merging streams; empty: the one on the PATH, if any.
    pub ffmpeg_path: String,
    /// Hosts whose pages go to the tool; a subdomain of an entry counts too.
    pub hosts: Vec<String>,
    pub quality: VideoQuality,
    pub parts: VideoParts,
    pub subtitle_languages: Vec<String>,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            tool_path: String::new(),
            ffmpeg_path: String::new(),
            hosts: DEFAULT_VIDEO_HOSTS.iter().map(|h| (*h).to_string()).collect(),
            quality: VideoQuality::default(),
            parts: VideoParts::default(),
            subtitle_languages: vec![DEFAULT_SUBTITLE_LANGUAGE.to_string()],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct GeneralSettings {
    /// Empty until the shell fills in the user's downloads folder.
    pub download_dir: String,
    pub max_downloads: u32,
    pub max_per_host: u32,
    pub max_chunks: u32,
    pub speed_limit_bps: Option<u64>,
    /// Kept apart from the value so toggling does not lose the number.
    pub speed_limit_enabled: bool,
    pub file_exists: FileExistsPolicy,
    pub autostart_on_launch: bool,
    pub max_retries: u32,
    pub on_finish: OnFinish,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            max_downloads: DEFAULT_MAX_DOWNLOADS,
            max_per_host: DEFAULT_MAX_PER_HOST,
            max_chunks: DEFAULT_MAX_CHUNKS,
            speed_limit_bps: None,
            speed_limit_enabled: false,
            file_exists: FileExistsPolicy::default(),
            autostart_on_launch: false,
            max_retries: DEFAULT_MAX_RETRIES,
            on_finish: OnFinish::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ConnectionSettings {
    pub proxies: Vec<ProxyEntry>,
    pub connect_timeout_secs: u64,
    pub read_timeout_secs: u64,
    pub user_agent: String,
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        Self {
            proxies: Vec::new(),
            connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS,
            read_timeout_secs: DEFAULT_READ_TIMEOUT_SECS,
            user_agent: default_user_agent(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct GrabberSettings {
    pub clipboard_watch: bool,
    pub auto_add: bool,
    pub check_parallel: u32,
    pub check_per_host: u32,
}

impl Default for GrabberSettings {
    fn default() -> Self {
        Self {
            clipboard_watch: false,
            auto_add: false,
            check_parallel: DEFAULT_CHECK_PARALLEL,
            check_per_host: DEFAULT_CHECK_PER_HOST,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ExtractionSettings {
    pub enabled: bool,
    pub target: ExtractTarget,
    pub overwrite: bool,
    pub delete_archives: bool,
    pub passwords: Vec<String>,
}

impl Default for ExtractionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            target: ExtractTarget::default(),
            overwrite: false,
            delete_archives: false,
            passwords: Vec::new(),
        }
    }
}

/// The password itself lives in the OS credential store, never here.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct LoginHost {
    pub host: String,
    pub username: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: Theme,
    pub language: Language,
    pub density: Density,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct TraySettings {
    pub close_to_tray: bool,
    pub notify_finished: bool,
    pub notify_failed: bool,
}

impl Default for TraySettings {
    fn default() -> Self {
        Self {
            close_to_tray: false,
            notify_finished: true,
            notify_failed: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    /// Counts every change the engine has applied to the settings, whoever made it (a
    /// save from the UI, a login added or removed, a learned archive password, the
    /// download folder filled in at first start). A save based on an older revision is
    /// refused (`SETTINGS_CHANGED_MEANWHILE`), so it cannot undo a change it never saw.
    /// A counter of one run: the engine starts it at `FIRST_REVISION` every time it
    /// loads the settings, whatever the file holds.
    pub revision: u64,
    pub general: GeneralSettings,
    pub connection: ConnectionSettings,
    pub grabber: GrabberSettings,
    pub packagizer: Vec<PackagizerRule>,
    pub filters: Vec<FilterRule>,
    pub extraction: ExtractionSettings,
    pub login_hosts: Vec<LoginHost>,
    pub appearance: AppearanceSettings,
    pub tray: TraySettings,
    pub video: VideoSettings,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_defaults() {
        let v = Settings::default().video;
        assert!(!v.enabled && v.tool_path.is_empty() && v.ffmpeg_path.is_empty());
        assert_eq!(v.hosts, DEFAULT_VIDEO_HOSTS);
        assert_eq!(v.quality, VideoQuality::Best);
        assert_eq!(
            v.parts,
            VideoParts {
                video: true,
                audio: false,
                subtitles: false,
                thumbnail: false,
                description: false
            }
        );
        assert_eq!(v.subtitle_languages, ["en"]);
    }

    #[test]
    fn old_settings_files_load_without_the_group() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.video, VideoSettings::default());
    }
}
