//! The plugin for video pages on the hosts the user listed: the video tool (yt-dlp, a
//! program the user adds) tells what is behind a page, and each part of a video (the
//! video, its audio, subtitles, thumbnail, description) becomes a link the tool
//! downloads. Nothing here starts the tool while video sites are switched off.
//!
//! The plugin is called from the engine's spawned tasks (checks, page scans, transfers),
//! never on the engine task itself, except `handles`, `rules` and `settings_changed`,
//! which only read or copy the settings.

mod args;
mod cache;
mod ffmpeg;
mod meta;
mod query;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::Duration;

use async_trait::async_trait;
use ferrofetch_shared::links::{host_listed, media_part, MediaPart};
use ferrofetch_shared::{Availability, Settings, VideoSettings};
use tokio::sync::OnceCell;
use url::Url;

pub use args::{download_args, format_selection, query_args};
pub use meta::{parse_listing, part_file_name, part_links, Listing, MediaInfo, LIVE_NOT_SUPPORTED};
pub use query::tool_json;

use cache::MediaCache;
use ffmpeg::{Ffmpeg, SearchPath};
use query::QueryError;

use super::host_plugin::{
    CheckResult, Crawled, HostPlugin, HostRules, PluginContext, PluginError, ProxyRoute, Resolved,
    ToolJob,
};
use crate::constants::TOOL_QUERY_SECS;
use crate::transfer::{file_name_from_response, sanitize_file_name};

/// Why nothing is done for a video link while the feature is off.
pub const FEATURE_OFF: &str = "Video sites are switched off in the settings.";
/// Why nothing is done while the feature is on but the tool's path is not set.
pub const NO_TOOL: &str = "The video tool is not set up yet (Settings, Video sites).";
/// Why a video page itself cannot be downloaded: only its parts can.
pub const SCAN_FIRST: &str = "Scan this page for its videos first.";
/// Why the tool is not run while the proxy in use needs a login: its password would be
/// on the tool's command line, which every program on the machine can read.
pub const PROXY_NEEDS_LOGIN: &str = "yt-dlp cannot use a proxy that needs a login yet; \
     switch the proxy off or remove its login to fetch videos.";
/// Why a video failed when the tool found no file that holds both picture and sound and
/// no ffmpeg is there to join the separate ones (the tool's own words name no cause).
pub const NEEDS_FFMPEG: &str = "This video is only offered as separate picture and sound. \
     Install ffmpeg, or set its location under Settings, Video sites, to download it.";
/// The engine resolves a link with its work folder; without one no tool can run.
const NO_WORK_FOLDER: &str = "No work folder was given for the video tool.";

/// One video download at a time, in one piece: the tool fetches the file itself and
/// continues its own partial file.
const TOOL_CHUNKS: u8 = 1;

/// Video pages and their parts, through the video tool.
pub struct ToolMedia {
    /// A copy of the settings group `video`, replaced whole on every change.
    video: RwLock<VideoSettings>,
    cache: Mutex<MediaCache>,
    /// Questions to the tool running now, by page: checks of a video's parts arriving
    /// together share one run of the tool and its answer.
    lookups: Mutex<HashMap<String, Arc<OnceCell<Lookup>>>>,
    query_timeout: Duration,
    /// Where ffmpeg is: the path set, or the one found on the PATH (kept until the
    /// settings change).
    ffmpeg: Ffmpeg,
}

/// What a check learned about a video page.
#[derive(Clone)]
enum Lookup {
    Found(MediaInfo),
    /// The tool says it is not there (it ended with an error).
    Gone,
    Live,
    /// The tool could not be asked, did not answer in time, or answered nonsense.
    Unknown,
}

impl ToolMedia {
    pub fn new() -> ToolMedia {
        ToolMedia::with_query_timeout(Duration::from_secs(TOOL_QUERY_SECS))
    }

    /// With questions to the tool given up after `timeout` (tests use a short one).
    pub fn with_query_timeout(timeout: Duration) -> ToolMedia {
        ToolMedia {
            video: RwLock::new(VideoSettings::default()),
            cache: Mutex::new(MediaCache::default()),
            lookups: Mutex::new(HashMap::new()),
            query_timeout: timeout,
            ffmpeg: Ffmpeg::new(SearchPath::Process),
        }
    }

    /// With ffmpeg looked for in the folders of `path_var` (a PATH value) instead of the
    /// process's PATH: tests give folders of their own, so what they see never depends
    /// on what the machine has installed.
    pub fn with_search_path(mut self, path_var: OsString) -> ToolMedia {
        self.ffmpeg = Ffmpeg::new(SearchPath::Given(path_var));
        self
    }

    fn video(&self) -> RwLockReadGuard<'_, VideoSettings> {
        // The settings are replaced whole; a panic elsewhere cannot leave them half set.
        self.video.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tool's path, when the feature is on and the tool is set.
    fn tool(video: &VideoSettings) -> Result<PathBuf, PluginError> {
        if !video.enabled {
            return Err(PluginError::Failed(FEATURE_OFF.into()));
        }
        if video.tool_path.is_empty() {
            return Err(PluginError::Failed(NO_TOOL.into()));
        }
        Ok(PathBuf::from(&video.tool_path))
    }

    fn cached(&self, key: &str) -> Option<MediaInfo> {
        lock(&self.cache).get(key)
    }

    fn remember(&self, videos: &[MediaInfo]) {
        let mut cache = lock(&self.cache);
        for video in videos {
            cache.put(video.url.as_str().to_string(), video.clone());
        }
    }

    /// What the tool says about the video at `page` (no fragment), from the cache or
    /// from one run of the tool shared with every check of the same page meanwhile.
    async fn look_up(&self, cx: &PluginContext, page: &Url) -> Lookup {
        let key = page.as_str();
        if let Some(info) = self.cached(key) {
            return Lookup::Found(info);
        }
        let Ok(program) = ToolMedia::tool(&self.video()) else {
            return Lookup::Unknown;
        };
        let Ok(proxy) = tool_proxy(cx) else {
            return Lookup::Unknown;
        };
        let shared = SharedLookup::join(&self.lookups, key);
        shared
            .cell()
            .get_or_init(|| async {
                // A run that ended just before this one joined has filled the cache.
                if let Some(info) = self.cached(key) {
                    return Lookup::Found(info);
                }
                self.ask_tool(&program, page, proxy.as_deref()).await
            })
            .await
            .clone()
    }

    async fn ask_tool(&self, program: &std::path::Path, page: &Url, proxy: Option<&str>) -> Lookup {
        let json = match query::ask(program, page, proxy, self.query_timeout).await {
            Ok(json) => json,
            Err(QueryError::Refused(_)) => return Lookup::Gone,
            Err(_) => return Lookup::Unknown,
        };
        let listing = match parse_listing(&json, page) {
            Ok(listing) => listing,
            Err(PluginError::Failed(reason)) if reason == LIVE_NOT_SUPPORTED => {
                return Lookup::Live
            }
            Err(_) => return Lookup::Unknown,
        };
        // The page's own video; a page that is a list of several names none of them.
        let video = match listing.videos.iter().find(|v| v.url == *page) {
            Some(v) => v.clone(),
            None if listing.videos.len() == 1 => listing.videos[0].clone(),
            None => return Lookup::Unknown,
        };
        self.remember(std::slice::from_ref(&video));
        // Also under the link it was asked for, when the site's own link differs.
        lock(&self.cache).put(page.as_str().to_string(), video.clone());
        Lookup::Found(video)
    }
}

impl Default for ToolMedia {
    fn default() -> Self {
        ToolMedia::new()
    }
}

/// A run of the tool for one page that checks share, and the cleanup of its entry once
/// nobody waits for it any more (also when a check is dropped while it waits).
struct SharedLookup<'a> {
    map: &'a Mutex<HashMap<String, Arc<OnceCell<Lookup>>>>,
    key: String,
    /// Always `Some` until dropped: taken out in `drop`, so the reference is let go of
    /// under the map's lock.
    cell: Option<Arc<OnceCell<Lookup>>>,
}

impl<'a> SharedLookup<'a> {
    fn join(map: &'a Mutex<HashMap<String, Arc<OnceCell<Lookup>>>>, key: &str) -> SharedLookup<'a> {
        let cell = lock(map).entry(key.to_string()).or_default().clone();
        SharedLookup {
            map,
            key: key.to_string(),
            cell: Some(cell),
        }
    }

    fn cell(&self) -> &OnceCell<Lookup> {
        self.cell.as_ref().expect("taken only in drop")
    }
}

/// References to a run's entry when only the map holds it.
const MAP_ONLY: usize = 1;

impl Drop for SharedLookup<'_> {
    fn drop(&mut self) {
        let mut map = lock(self.map);
        // This waiter's reference goes under the lock, which every waiter takes to join
        // and to leave: two leaving at once cannot each see the other's reference still
        // there and both keep an entry nobody waits for (whose answer would then be
        // served for good).
        drop(self.cell.take());
        if map
            .get(&self.key)
            .is_some_and(|cell| Arc::strong_count(cell) == MAP_ONLY)
        {
            map.remove(&self.key);
        }
    }
}

/// The proxy the tool is told to use for a call: the one the engine's own client for
/// that call goes through, so the tool never goes out where the engine would not. A
/// proxy that needs a login is refused (see `PROXY_NEEDS_LOGIN`).
fn tool_proxy(cx: &PluginContext) -> Result<Option<String>, PluginError> {
    match &cx.proxy {
        ProxyRoute::Direct => Ok(None),
        ProxyRoute::Open(url) => Ok(Some(url.clone())),
        ProxyRoute::WithLogin => Err(PluginError::Failed(PROXY_NEEDS_LOGIN.into())),
    }
}

/// Whether the plugin takes `url` under `video`: the feature is on, the tool is set and
/// the link's host is on the list.
fn takes(video: &VideoSettings, url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    video.enabled && !video.tool_path.is_empty() && host_listed(host, &video.hosts)
}

/// Whether a run of the tool for `url` started under `old` must end now that the
/// settings are `new`: the plugin no longer takes the link (video sites off, its host
/// off the list, no tool), or the tool is another program. Ended at once, the user's
/// "off" also stops a download that would otherwise run for hours.
pub fn tool_run_outdated(old: &VideoSettings, new: &VideoSettings, url: &Url) -> bool {
    !takes(new, url) || old.tool_path != new.tool_path
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // Only plain maps are kept behind these locks; a panic cannot leave them inconsistent.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

/// A name and nothing else known about a link.
fn described(name: String, availability: Availability) -> CheckResult {
    CheckResult {
        name,
        size: None,
        availability,
        resumable: None,
        checksum: None,
    }
}

/// A title worth naming a package after.
fn package_name(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty()).then(|| sanitize_file_name(title))
}

#[async_trait]
impl HostPlugin for ToolMedia {
    fn id(&self) -> &'static str {
        "tool-media"
    }

    fn handles(&self, url: &Url) -> bool {
        takes(&self.video(), url)
    }

    fn expands(&self, url: &Url) -> bool {
        // A video page, not one of its parts: its parts are what is downloaded.
        self.handles(url) && media_part(url).is_none()
    }

    fn rules(&self, _host: &str) -> HostRules {
        HostRules {
            max_chunks: Some(TOOL_CHUNKS),
            max_downloads: None,
            resumable: Some(true),
        }
    }

    fn settings_changed(&self, settings: &Settings) {
        // Cloned before the lock is taken, so `handles` never waits on the copy.
        let video = settings.video.clone();
        *self.video.write().unwrap_or_else(PoisonError::into_inner) = video;
        // The next link looks for ffmpeg again: its setting may be another now, or the
        // user installed one and changed something to try again.
        self.ffmpeg.forget();
    }

    async fn crawl(&self, cx: &PluginContext, url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(self.crawl_named(cx, url).await?.links)
    }

    async fn crawl_named(&self, cx: &PluginContext, url: &Url) -> Result<Crawled, PluginError> {
        let program = ToolMedia::tool(&self.video())?;
        let proxy = tool_proxy(cx)?;
        let page = without_fragment(url);
        // Lets a test hold the crawl, so a kill lands before the tool has answered.
        #[cfg(feature = "test-util")]
        crate::transfer::fault::crawl_gate(&page).await;
        let json = tool_json(&program, &page, proxy.as_deref(), self.query_timeout).await?;
        let listing = parse_listing(&json, &page)?;
        self.remember(&listing.videos);
        let (parts, languages) = {
            let video = self.video();
            (video.parts, video.subtitle_languages.clone())
        };
        let links = listing
            .videos
            .iter()
            .flat_map(|v| part_links(v, &parts, &languages))
            .collect();
        let name = match (&listing.playlist_title, listing.videos.as_slice()) {
            (Some(title), _) => package_name(title),
            (None, [one]) => package_name(&one.title),
            (None, _) => None,
        };
        Ok(Crawled {
            package_name: name,
            links,
        })
    }

    async fn check(&self, cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        let Some(part) = media_part(url) else {
            // The page itself: its parts are found by scanning it.
            return Ok(described(
                file_name_from_response(url, None),
                Availability::WebPage,
            ));
        };
        let unnamed =
            |availability| Ok(described(file_name_from_response(url, None), availability));
        match self.look_up(cx, &without_fragment(url)).await {
            Lookup::Found(info) => Ok(CheckResult {
                name: part_file_name(&info.title, &part),
                // Only the video's size is told before the download.
                size: if part == MediaPart::Video {
                    info.size
                } else {
                    None
                },
                availability: Availability::Online,
                resumable: Some(true),
                checksum: None,
            }),
            Lookup::Gone => unnamed(Availability::Offline),
            Lookup::Live => unnamed(Availability::Unsupported),
            Lookup::Unknown => unnamed(Availability::Unknown),
        }
    }

    async fn resolve(
        &self,
        cx: &PluginContext,
        url: &Url,
        _answer: Option<String>,
    ) -> Result<Resolved, PluginError> {
        // Only builds the command line: the engine resolves a link more than once (a
        // paused link, a retry), and the tool runs only as the transfer.
        // A copy: the guard must not be held across the ffmpeg search below.
        let video = self.video().clone();
        let program = ToolMedia::tool(&video)?;
        let Some(part) = media_part(url) else {
            return Err(PluginError::Failed(SCAN_FIRST.into()));
        };
        let Some(slot) = &cx.download else {
            return Err(PluginError::Failed(NO_WORK_FOLDER.into()));
        };
        let proxy = tool_proxy(cx)?;
        let ffmpeg = self.ffmpeg.locate(&video.ffmpeg_path).await;
        let args = download_args(
            &video,
            ffmpeg.as_deref(),
            &part,
            url,
            slot,
            proxy.as_deref(),
        );
        // Without ffmpeg only files that hold both picture and sound are asked for; when
        // the site offers none, that is the reason, not the tool's own words.
        let unavailable_format_reason =
            (ffmpeg.is_none() && part == MediaPart::Video).then(|| NEEDS_FFMPEG.to_string());
        Ok(Resolved::Tool(ToolJob {
            program,
            args,
            dir: slot.dir.clone(),
            unavailable_format_reason,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    fn settings(enabled: bool, tool_path: &str, hosts: &[&str]) -> Settings {
        let mut s = Settings::default();
        s.video.enabled = enabled;
        s.video.tool_path = tool_path.into();
        s.video.hosts = hosts.iter().map(|h| h.to_string()).collect();
        s
    }

    #[test]
    fn handles_only_when_on_configured_and_listed() {
        let plugin = ToolMedia::new();
        let page = url("https://www.video.example/w");
        // Off until the engine hands over settings that switch it on.
        assert!(!plugin.handles(&page));
        plugin.settings_changed(&settings(false, "C:\\t\\yt-dlp.exe", &["video.example"]));
        assert!(!plugin.handles(&page));
        plugin.settings_changed(&settings(true, "", &["video.example"]));
        assert!(!plugin.handles(&page));
        plugin.settings_changed(&settings(true, "C:\\t\\yt-dlp.exe", &["video.example"]));
        assert!(plugin.handles(&page));
        assert!(plugin.handles(&url("https://www.video.example/w#ferrofetch-part=video")));
        assert!(!plugin.handles(&url("https://other.example/w")));
        assert!(!plugin.handles(&url("ftp://video.example/w")));
        plugin.settings_changed(&settings(true, "C:\\t\\yt-dlp.exe", &["other.example"]));
        assert!(!plugin.handles(&page));
    }

    #[test]
    fn a_tool_run_is_outdated_when_the_settings_drop_it() {
        let on = settings(true, "C:\\t\\yt-dlp.exe", &["video.example"]).video;
        let part = url("https://www.video.example/w#ferrofetch-part=video");
        let with = |change: fn(&mut VideoSettings)| {
            let mut new = on.clone();
            change(&mut new);
            tool_run_outdated(&on, &new, &part)
        };
        assert!(!with(|_| {}));
        // Changes that leave the run as it is: the parts chosen, the quality, ffmpeg.
        assert!(!with(|v| v.parts.audio = !v.parts.audio));
        assert!(!with(|v| v.hosts.push("other.example".into())));
        assert!(with(|v| v.enabled = false));
        assert!(with(|v| v.hosts = vec!["other.example".into()]));
        assert!(with(|v| v.tool_path = "C:\\other\\yt-dlp.exe".into()));
        assert!(with(|v| v.tool_path.clear()));
    }

    #[test]
    fn a_shared_lookup_leaves_the_map_with_its_last_waiter() {
        let map = Mutex::new(HashMap::new());
        let first = SharedLookup::join(&map, "p");
        let second = SharedLookup::join(&map, "p");
        assert!(std::ptr::eq(first.cell(), second.cell()));
        drop(first);
        assert_eq!(lock(&map).len(), 1, "the second still waits");
        drop(second);
        assert!(lock(&map).is_empty());
        // Waiters leaving from several threads at once never leave an entry behind.
        for _ in 0..200 {
            std::thread::scope(|scope| {
                let waiters: Vec<_> = (0..4).map(|_| SharedLookup::join(&map, "p")).collect();
                for waiter in waiters {
                    scope.spawn(move || drop(waiter));
                }
            });
            assert!(lock(&map).is_empty());
        }
    }

    #[test]
    fn rules_keep_the_tool_in_one_piece() {
        let rules = ToolMedia::new().rules("video.example");
        assert_eq!(
            (rules.max_chunks, rules.resumable, rules.max_downloads),
            (Some(1), Some(true), None)
        );
    }
}
