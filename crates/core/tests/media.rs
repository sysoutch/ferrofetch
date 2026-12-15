//! The video plugin (`tool_media`) against the fake tool (`ferrofetch-faketool`): first
//! on its own (crawling a page into part links, checking parts, building the download
//! job, and that nothing runs while video sites are off), then in the engine, where a
//! video page added to the Link Grabber becomes a package of its parts. Nothing here
//! reaches the internet: the fake tool only looks at its arguments and URL, and the URLs
//! point at a port nobody serves.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::ffi::OsString;

use common::{all_finished, harness, harness_with_registry, until_on, wait_for, Harness};
use ferrofetch_core::fault;
use ferrofetch_core::plugins::tool_media::{
    download_args, LIVE_NOT_SUPPORTED, NEEDS_FFMPEG, PROXY_NEEDS_LOGIN,
};
use ferrofetch_core::plugins::{
    HostPlugin, PluginContext, PluginError, ProxyRoute, Registry, Resolved, ToolJob, ToolMedia,
    ToolSlot, FEATURE_OFF,
};
use ferrofetch_core::storage::Store;
use ferrofetch_core::tools::program_names;
use ferrofetch_shared::links::{with_media_part, MediaPart};
use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, LinkInfo, LinkState, ListKind, Notice,
    PackageInfo, Priority, ProxyEntry, ProxyKind, Selection, Settings, Snapshot, ToolProgram,
    VideoParts,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::Value;
use tempfile::TempDir;
use url::Url;

/// Where the test pages "are": nothing listens there, and nothing needs to.
const SITE: &str = "http://127.0.0.1:9";
/// A short question timeout for the hanging tool, and the bound its give-up must meet.
const SHORT_QUERY: Duration = Duration::from_millis(300);
const GIVES_UP_WITHIN: Duration = Duration::from_secs(2);
/// What the fake tool reports as every video's size.
const FAKE_SIZE: u64 = 1_048_576;

/// The fake tool, built with this crate's `test-util` feature.
fn fake_tool() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ferrofetch-faketool"))
}

/// Video sites on, the fake tool as the tool, the test site listed, `parts` chosen.
fn settings(parts: VideoParts) -> Settings {
    let mut s = Settings::default();
    s.video.enabled = true;
    s.video.tool_path = fake_tool().to_string_lossy().into_owned();
    s.video.hosts = vec!["127.0.0.1".into()];
    s.video.parts = parts;
    s
}

fn video_only() -> VideoParts {
    VideoParts {
        video: true,
        ..VideoParts::default()
    }
}

fn three_parts() -> VideoParts {
    VideoParts {
        video: true,
        audio: true,
        thumbnail: true,
        ..VideoParts::default()
    }
}

/// The plugin with `settings`, finding no ffmpeg on the PATH: what a test sees never
/// depends on what this machine has installed.
fn plugin(settings: &Settings) -> ToolMedia {
    plugin_searching(settings, OsString::new())
}

/// The plugin with `settings`, looking for ffmpeg in the folders of `path_var` only.
fn plugin_searching(settings: &Settings, path_var: OsString) -> ToolMedia {
    let plugin = ToolMedia::new().with_search_path(path_var);
    plugin.settings_changed(settings);
    plugin
}

/// A folder holding a dummy ffmpeg (never run: the fake tool only takes its path), and
/// a PATH value of that folder alone.
struct FfmpegFolder {
    _dir: TempDir,
    file: PathBuf,
    path_var: OsString,
}

impl FfmpegFolder {
    fn new() -> FfmpegFolder {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join(program_names(ToolProgram::Ffmpeg)[0]);
        std::fs::write(&file, b"not really ffmpeg").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_var = std::env::join_paths([dir.path()]).unwrap();
        FfmpegFolder { _dir: dir, file, path_var }
    }
}

fn cx(download: Option<ToolSlot>) -> PluginContext {
    PluginContext {
        client: reqwest::Client::new(),
        basic_auth: None,
        download,
        proxy: ProxyRoute::Direct,
    }
}

/// `cx`, with the engine's client going through `proxy`.
fn cx_via(download: Option<ToolSlot>, proxy: ProxyRoute) -> PluginContext {
    PluginContext {
        proxy,
        ..cx(download)
    }
}

/// The arguments of one recorded call.
fn args_of(call: &Value) -> Vec<String> {
    call["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect()
}

/// Where the test proxy "is": the fake tool opens no connection, so nothing listens.
const PROXY: &str = "http://127.0.0.1:3128";

/// `SITE` + `path`, with `log=<log>` when given.
fn page(path: &str, log: Option<&Path>) -> Url {
    let mut raw = format!("{SITE}{path}");
    if let Some(log) = log {
        let encoded = utf8_percent_encode(&log.to_string_lossy(), NON_ALPHANUMERIC).to_string();
        raw.push_str(&format!("?log={encoded}"));
    }
    Url::parse(&raw).unwrap()
}

/// Every call the fake tool recorded in `log`; none when it never ran.
fn log_lines(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .map(|text| {
            text.lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        })
        .unwrap_or_default()
}

fn fragments(links: &[Url]) -> Vec<String> {
    links
        .iter()
        .map(|u| u.fragment().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn crawl_of_a_video_gives_its_parts_and_name() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(three_parts()));
    let found = p
        .crawl_named(&cx(None), &page("/watch/a", Some(&log)))
        .await
        .unwrap();
    assert_eq!(found.package_name.as_deref(), Some("Clip a"));
    assert_eq!(
        fragments(&found.links),
        [
            "ferrofetch-part=video",
            "ferrofetch-part=audio",
            "ferrofetch-part=thumbnail"
        ]
    );
    // `crawl` is the same, without the name.
    assert_eq!(
        p.crawl(&cx(None), &page("/watch/a", None)).await.unwrap(),
        found
            .links
            .iter()
            .map(|u| {
                let mut u = u.clone();
                u.set_query(None);
                u
            })
            .collect::<Vec<_>>()
    );
    // The query ran from the tool's own folder with the options it must have.
    let calls = log_lines(&log);
    assert_eq!(calls.len(), 1);
    let cwd = PathBuf::from(calls[0]["cwd"].as_str().unwrap());
    assert_eq!(
        cwd.canonicalize().unwrap(),
        fake_tool().parent().unwrap().canonicalize().unwrap()
    );
    let args: Vec<&str> = calls[0]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(
        &args[..5],
        [
            "--ignore-config",
            "--dump-single-json",
            "--flat-playlist",
            "--no-warnings",
            "--"
        ]
    );
}

#[tokio::test]
async fn crawl_of_a_playlist_names_the_package_after_it() {
    let p = plugin(&settings(video_only()));
    let found = p
        .crawl_named(&cx(None), &page("/list/3", None))
        .await
        .unwrap();
    assert_eq!(found.package_name.as_deref(), Some("List 3"));
    let links: Vec<String> = found.links.iter().map(Url::to_string).collect();
    assert_eq!(
        links,
        (1..=3)
            .map(|i| format!("{SITE}/watch/v{i}#ferrofetch-part=video"))
            .collect::<Vec<_>>()
    );
    // The entries' titles were learned with the list: their checks need no tool run.
    let checked = p.check(&cx(None), &found.links[1]).await.unwrap();
    assert_eq!(
        (checked.name.as_str(), checked.size, checked.availability),
        ("Clip v2.mp4", None, Availability::Online)
    );
}

#[tokio::test]
async fn check_names_parts_without_a_second_tool_run() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(three_parts()));
    let found = p
        .crawl_named(&cx(None), &page("/watch/a", Some(&log)))
        .await
        .unwrap();
    assert_eq!(found.links.len(), 3);
    let mut seen = Vec::new();
    for link in &found.links {
        // The links keep the page's query, so a second run would be in the log.
        assert!(link.query().unwrap().starts_with("log="), "{link}");
        let c = p.check(&cx(None), link).await.unwrap();
        assert_eq!(c.availability, Availability::Online);
        assert_eq!(c.resumable, Some(true));
        seen.push((c.name, c.size));
    }
    assert_eq!(
        seen,
        [
            ("Clip a.mp4".to_string(), Some(FAKE_SIZE)),
            ("Clip a.m4a".to_string(), None),
            ("Clip a.jpg".to_string(), None)
        ]
    );
    assert_eq!(log_lines(&log).len(), 1);
}

#[tokio::test]
async fn check_after_a_restart_asks_the_tool_once() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(three_parts()));
    let video = page("/watch/b", Some(&log));
    let (v, a) = (
        with_media_part(&video, &MediaPart::Video),
        with_media_part(&video, &MediaPart::Audio),
    );
    // Checks of one video's parts arriving together share the tool's run.
    let (cx1, cx2) = (cx(None), cx(None));
    let (first, second) = tokio::join!(p.check(&cx1, &v), p.check(&cx2, &a));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(
        (first.name.as_str(), first.size, first.availability),
        ("Clip b.mp4", Some(FAKE_SIZE), Availability::Online)
    );
    assert_eq!(
        (second.name.as_str(), second.availability),
        ("Clip b.m4a", Availability::Online)
    );
    // And one after them is answered from what they learned.
    let thumb = p
        .check(&cx(None), &with_media_part(&video, &MediaPart::Thumbnail))
        .await
        .unwrap();
    assert_eq!(thumb.name, "Clip b.jpg");
    assert_eq!(log_lines(&log).len(), 1);
}

#[tokio::test]
async fn an_unavailable_video_is_offline() {
    let p = plugin(&settings(video_only()));
    let gone = with_media_part(&page("/gone", None), &MediaPart::Video);
    assert_eq!(
        p.check(&cx(None), &gone).await.unwrap().availability,
        Availability::Offline
    );
    // A crawl says why, in the tool's words.
    let err = p
        .crawl_named(&cx(None), &page("/gone", None))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        PluginError::Failed("[fake] gone: Video unavailable".into())
    );
}

#[tokio::test]
async fn a_page_without_a_part_is_a_web_page() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(video_only()));
    let c = p
        .check(&cx(None), &page("/watch/a", Some(&log)))
        .await
        .unwrap();
    assert_eq!(c.availability, Availability::WebPage);
    assert!(!log.exists(), "a page check must not run the tool");
    let err = p
        .resolve(&cx(None), &page("/watch/a", None), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        PluginError::Failed("Scan this page for its videos first.".into())
    );
}

#[tokio::test]
async fn a_hanging_tool_is_given_up_on() {
    let p = ToolMedia::with_query_timeout(SHORT_QUERY);
    p.settings_changed(&settings(video_only()));
    let started = Instant::now();
    let err = p
        .crawl_named(&cx(None), &page("/hang", None))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Network(_)), "{err:?}");
    assert!(
        started.elapsed() < GIVES_UP_WITHIN,
        "{:?}",
        started.elapsed()
    );
    let started = Instant::now();
    let hang = with_media_part(&page("/hang", None), &MediaPart::Video);
    assert_eq!(
        p.check(&cx(None), &hang).await.unwrap().availability,
        Availability::Unknown
    );
    assert!(
        started.elapsed() < GIVES_UP_WITHIN,
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn garbage_and_live_are_refused() {
    let p = plugin(&settings(video_only()));
    let garbage = p
        .crawl_named(&cx(None), &page("/garbage", None))
        .await
        .unwrap_err();
    assert_eq!(
        garbage,
        PluginError::Failed("yt-dlp answered with something that is not JSON".into())
    );
    let live = p
        .crawl_named(&cx(None), &page("/live", None))
        .await
        .unwrap_err();
    assert_eq!(live, PluginError::Failed(LIVE_NOT_SUPPORTED.into()));
    assert_eq!(LIVE_NOT_SUPPORTED, "Live streams are not supported.");
    let live_part = with_media_part(&page("/live", None), &MediaPart::Video);
    assert_eq!(
        p.check(&cx(None), &live_part).await.unwrap().availability,
        Availability::Unsupported
    );
    let garbage_part = with_media_part(&page("/garbage", None), &MediaPart::Video);
    assert_eq!(
        p.check(&cx(None), &garbage_part)
            .await
            .unwrap()
            .availability,
        Availability::Unknown
    );
}

#[tokio::test]
async fn resolve_builds_the_job_for_the_slot() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let s = settings(three_parts());
    let p = plugin(&s);
    let slot = ToolSlot {
        dir: tmp.path().join(".ferrofetch-tool-7"),
        rate_limit_bps: Some(50_000),
    };
    let link = with_media_part(&page("/watch/a", Some(&log)), &MediaPart::Audio);
    let resolved = p
        .resolve(&cx(Some(slot.clone())), &link, None)
        .await
        .unwrap();
    let expected = ToolJob {
        program: fake_tool(),
        args: download_args(&s.video, None, &MediaPart::Audio, &link, &slot, None),
        dir: slot.dir.clone(),
        unavailable_format_reason: None,
    };
    assert_eq!(resolved, Resolved::Tool(expected));
    // Resolving only builds the command line; the tool runs as the transfer.
    assert!(!log.exists());
}

#[tokio::test]
async fn nothing_runs_while_the_feature_is_off() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let mut s = settings(three_parts());
    s.video.enabled = false;
    let p = plugin(&s);
    let video = page("/watch/a", Some(&log));
    let part = with_media_part(&video, &MediaPart::Video);
    assert!(!p.handles(&video) && !p.handles(&part));
    let off = PluginError::Failed(FEATURE_OFF.into());
    assert_eq!(p.crawl_named(&cx(None), &video).await.unwrap_err(), off);
    assert_eq!(p.crawl(&cx(None), &video).await.unwrap_err(), off);
    let slot = ToolSlot {
        dir: tmp.path().join(".ferrofetch-tool-1"),
        rate_limit_bps: None,
    };
    assert_eq!(
        p.resolve(&cx(Some(slot)), &part, None).await.unwrap_err(),
        off
    );
    assert_eq!(
        p.check(&cx(None), &part).await.unwrap().availability,
        Availability::Unknown
    );
    assert!(!log.exists(), "the tool ran while video sites were off");
}

#[tokio::test]
async fn a_tool_path_that_is_not_full_is_never_started() {
    let mut s = settings(video_only());
    s.video.tool_path = "ferrofetch-faketool".into();
    let p = plugin(&s);
    let err = p
        .crawl_named(&cx(None), &page("/watch/a", None))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, PluginError::Failed(reason) if reason.contains("not a full path")),
        "{err:?}"
    );
}

/// More videos than the plugin remembered before: every entry must still be known.
const LONG_PLAYLIST: usize = 2100;

#[tokio::test]
async fn a_long_playlist_is_checked_from_what_its_crawl_learned() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(video_only()));
    let list = page(&format!("/list/{LONG_PLAYLIST}"), Some(&log));
    let found = p.crawl_named(&cx(None), &list).await.unwrap();
    assert_eq!(found.links.len(), LONG_PLAYLIST);
    // The first entry is the one a too small memory forgets first.
    for (index, link) in [(1, &found.links[0]), (LONG_PLAYLIST, &found.links[LONG_PLAYLIST - 1])] {
        let checked = p.check(&cx(None), link).await.unwrap();
        assert_eq!(
            (checked.name, checked.availability),
            (format!("Clip v{index}.mp4"), Availability::Online)
        );
    }
    assert_eq!(log_lines(&log).len(), 1, "a part's check asked the tool again");
}

#[tokio::test]
async fn the_tool_goes_through_the_engines_proxy() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let s = settings(video_only());
    let via = || cx_via(None, ProxyRoute::Open(PROXY.into()));
    let found = plugin(&s)
        .crawl_named(&via(), &page("/watch/a", Some(&log)))
        .await
        .unwrap();
    // A plugin that has not seen the crawl asks the tool again, through the proxy too.
    let checked = plugin(&s).check(&via(), &found.links[0]).await.unwrap();
    assert_eq!(checked.availability, Availability::Online);
    let calls = log_lines(&log);
    assert_eq!(calls.len(), 2);
    for call in &calls {
        let args = args_of(call);
        assert_eq!(args[..3], ["--ignore-config", "--proxy", PROXY], "{call}");
        assert_eq!(args[args.len() - 2], "--", "{call}");
    }
    // The download's command line carries it as well.
    let slot = ToolSlot {
        dir: tmp.path().join(".ferrofetch-tool-7"),
        rate_limit_bps: None,
    };
    let resolved = plugin(&s)
        .resolve(&cx_via(Some(slot.clone()), ProxyRoute::Open(PROXY.into())), &found.links[0], None)
        .await
        .unwrap();
    let Resolved::Tool(job) = resolved else {
        panic!("{resolved:?}")
    };
    assert_eq!(job.args[..3], ["--ignore-config", "--proxy", PROXY]);
    assert_eq!(job.args.last(), found.links[0].as_str().split('#').next().map(str::to_string).as_ref());
}

#[tokio::test]
async fn a_proxy_with_a_login_starts_no_tool() {
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let p = plugin(&settings(three_parts()));
    let login = || cx_via(None, ProxyRoute::WithLogin);
    let page_url = page("/watch/a", Some(&log));
    let refused = |r: Result<_, PluginError>| {
        matches!(r, Err(PluginError::Failed(reason)) if reason == PROXY_NEEDS_LOGIN)
    };
    assert!(refused(p.crawl_named(&login(), &page_url).await.map(|_| ())));
    let part = with_media_part(&page_url, &MediaPart::Video);
    let checked = p.check(&login(), &part).await.unwrap();
    assert_eq!(checked.availability, Availability::Unknown);
    let slot = ToolSlot {
        dir: tmp.path().join(".ferrofetch-tool-7"),
        rate_limit_bps: None,
    };
    let resolved = p
        .resolve(&cx_via(Some(slot), ProxyRoute::WithLogin), &part, None)
        .await;
    assert!(refused(resolved.map(|_| ())));
    assert!(!log.exists(), "the tool ran with a proxy that needs a login");
}

/// The value after `option` in `args`, if it is there.
fn option_value<'a>(args: &'a [String], option: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == option)?;
    args.get(at + 1).map(String::as_str)
}

/// The tool job `p` builds for the video part of `/watch/a`.
async fn video_job(p: &ToolMedia, dir: &Path) -> ToolJob {
    let slot = ToolSlot {
        dir: dir.join(".ferrofetch-tool-7"),
        rate_limit_bps: None,
    };
    let part = with_media_part(&page("/watch/a", None), &MediaPart::Video);
    match p.resolve(&cx(Some(slot)), &part, None).await.unwrap() {
        Resolved::Tool(job) => job,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn ffmpeg_on_the_path_is_handed_to_the_tool() {
    let tmp = TempDir::new().unwrap();
    let ffmpeg = FfmpegFolder::new();
    let p = plugin_searching(&settings(video_only()), ffmpeg.path_var.clone());
    let job = video_job(&p, tmp.path()).await;
    let found = ffmpeg.file.to_string_lossy();
    assert_eq!(option_value(&job.args, "--ffmpeg-location"), Some(found.as_ref()));
    assert_eq!(option_value(&job.args, "-f"), Some("bv*+ba/b"));
    // With ffmpeg there, a missing format is the tool's own words.
    assert_eq!(job.unavailable_format_reason, None);
    // Without one, only files holding both are asked for, and a missing one is explained.
    let job = video_job(&plugin(&settings(video_only())), tmp.path()).await;
    assert_eq!(option_value(&job.args, "--ffmpeg-location"), None);
    assert_eq!(option_value(&job.args, "-f"), Some("b"));
    assert_eq!(job.unavailable_format_reason.as_deref(), Some(NEEDS_FFMPEG));
}

#[tokio::test]
async fn a_set_ffmpeg_path_wins_over_the_path() {
    let tmp = TempDir::new().unwrap();
    let on_path = FfmpegFolder::new();
    let mine = FfmpegFolder::new();
    let mut s = settings(video_only());
    s.video.ffmpeg_path = mine.file.to_string_lossy().into_owned();
    let p = plugin_searching(&s, on_path.path_var.clone());
    let job = video_job(&p, tmp.path()).await;
    assert_eq!(
        option_value(&job.args, "--ffmpeg-location"),
        Some(s.video.ffmpeg_path.as_str())
    );
    assert_eq!(option_value(&job.args, "-f"), Some("bv*+ba/b"));
}

#[tokio::test]
async fn the_ffmpeg_search_is_reused_until_the_settings_change() {
    let tmp = TempDir::new().unwrap();
    let ffmpeg = FfmpegFolder::new();
    let s = settings(video_only());
    let p = plugin_searching(&s, ffmpeg.path_var.clone());
    let found = ffmpeg.file.to_string_lossy().into_owned();
    let location = |job: &ToolJob| option_value(&job.args, "--ffmpeg-location").map(str::to_string);
    assert_eq!(location(&video_job(&p, tmp.path()).await), Some(found.clone()));
    // Gone from the disk, but not looked for again: the answer is remembered.
    std::fs::remove_file(&ffmpeg.file).unwrap();
    assert_eq!(location(&video_job(&p, tmp.path()).await), Some(found));
    // Any change of the settings makes the next link look again.
    p.settings_changed(&s);
    let job = video_job(&p, tmp.path()).await;
    assert_eq!(location(&job), None);
    assert_eq!(option_value(&job.args, "-f"), Some("b"));
}

// ---------------------------------------------------------------- in the Link Grabber

/// The fragments of the three part links of a video, in order.
const THREE_FRAGMENTS: [&str; 3] = [
    "#ferrofetch-part=video",
    "#ferrofetch-part=audio",
    "#ferrofetch-part=thumbnail",
];
/// The prefix of a tool download's work folder (`tool_work_dir`).
const WORK_FOLDER_PREFIX: &str = ".ferrofetch-tool-";
/// How long each crawl in the limits test keeps the tool busy: long enough that crawls
/// started together would surely meet.
const OVERLAP_WINDOW_MS: u64 = 150;
/// How often the list database is looked at while waiting for a save.
const STORE_POLL: Duration = Duration::from_millis(20);

/// Video sites on with the fake tool, the test site listed and `parts` chosen; links
/// wait in the Grabber to be confirmed.
async fn video_on(h: &Harness, parts: VideoParts) {
    let video = settings(parts).video;
    h.settings(|s| {
        s.video = video;
        s.grabber.auto_add = false;
    })
    .await;
}

/// A paste of `text` with nothing chosen.
fn paste(text: &str) -> AddLinksRequest {
    AddLinksRequest {
        text: text.into(),
        save_to: None,
        package_name: None,
        archive_password: None,
        priority: Priority::Default,
        auto_extract: None,
        auto_start: false,
    }
}

/// No link is being checked or crawled any more, and `count` links exist.
async fn settled(h: &mut Harness, count: usize) -> Snapshot {
    h.until(&format!("{count} links settled"), |s| {
        s.links.len() == count && s.links.iter().all(|l| l.state != LinkState::Checking)
    })
    .await
}

fn grabber_package<'a>(snap: &'a Snapshot, name: &str) -> &'a PackageInfo {
    snap.packages
        .iter()
        .find(|p| p.list == ListKind::Grabber && p.name == name)
        .unwrap_or_else(|| panic!("no Grabber package {name}: {:?}", snap.packages))
}

fn links_of<'a>(snap: &'a Snapshot, p: &PackageInfo) -> Vec<&'a LinkInfo> {
    p.links
        .iter()
        .map(|id| snap.links.iter().find(|l| l.id == *id).unwrap())
        .collect()
}

fn names_of(snap: &Snapshot, p: &PackageInfo) -> Vec<String> {
    links_of(snap, p).iter().map(|l| l.name.clone()).collect()
}

/// Every file under `dir`, at any depth, but none in the engine's own data folder.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|n| n == "engine") {
            continue;
        }
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// How many links the list database holds right now, read beside the running engine
/// (the database lets a reader in while it writes).
fn stored_links(h: &Harness) -> usize {
    let store = Store::open(&h.data.path().join("engine")).unwrap();
    store.load().unwrap().links.len()
}

#[tokio::test]
async fn a_video_page_becomes_a_package_of_its_parts() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    h.engine.add_links(paste(page("/watch/a", None).as_str())).await.unwrap();
    let snap = settled(&mut h, 3).await;
    let p = grabber_package(&snap, "Clip a");
    assert_eq!(names_of(&snap, p), ["Clip a.mp4", "Clip a.m4a", "Clip a.jpg"]);
    for (l, fragment) in links_of(&snap, p).iter().zip(THREE_FRAGMENTS) {
        assert_eq!(l.availability, Availability::Online, "{}", l.name);
        assert!(l.url.ends_with(fragment), "{}", l.url);
    }
    assert_eq!(snap.packages.len(), 1, "{:?}", snap.packages);
    assert!(
        snap.links.iter().all(|l| l.url.contains('#')),
        "the page link is left: {:?}",
        snap.links
    );
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_playlist_becomes_one_package_named_after_it() {
    let mut h = harness().await;
    video_on(&h, video_only()).await;
    h.engine.add_links(paste(page("/list/3", None).as_str())).await.unwrap();
    let snap = settled(&mut h, 3).await;
    let p = grabber_package(&snap, "List 3");
    assert_eq!(names_of(&snap, p), ["Clip v1.mp4", "Clip v2.mp4", "Clip v3.mp4"]);
    assert_eq!(snap.packages.len(), 1, "{:?}", snap.packages);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn the_users_package_name_and_folder_win() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    let mine = h.data.path().join("mine");
    let req = AddLinksRequest {
        package_name: Some("Mine".into()),
        save_to: Some(mine.display().to_string()),
        ..paste(page("/watch/a", None).as_str())
    };
    h.engine.add_links(req).await.unwrap();
    let snap = settled(&mut h, 3).await;
    let p = grabber_package(&snap, "Mine");
    assert_eq!(p.save_to, mine.display().to_string());
    assert_eq!(names_of(&snap, p), ["Clip a.mp4", "Clip a.m4a", "Clip a.jpg"]);
    assert_eq!(snap.packages.len(), 1, "{:?}", snap.packages);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn adding_the_same_video_again_adds_nothing() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    let url = page("/watch/a", None).to_string();
    h.engine.add_links(paste(&url)).await.unwrap();
    let before = settled(&mut h, 3).await;
    h.engine.add_links(paste(&url)).await.unwrap();
    // The page link is there until its crawl ends; then its parts are all known.
    let after = settled(&mut h, 3).await;
    let ids = |s: &Snapshot| s.links.iter().map(|l| l.id).collect::<Vec<_>>();
    assert_eq!(ids(&after), ids(&before));
    assert_eq!(after.packages.len(), 1, "{:?}", after.packages);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn parts_download_into_the_package_folder() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    h.engine.add_links(paste(page("/watch/a", None).as_str())).await.unwrap();
    let snap = settled(&mut h, 3).await;
    let folder = PathBuf::from(&grabber_package(&snap, "Clip a").save_to);
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("all parts finished", all_finished).await;
    for name in ["Clip a.mp4", "Clip a.m4a", "Clip a.jpg"] {
        assert!(folder.join(name).is_file(), "{name} in {}", folder.display());
    }
    assert_eq!(folder, h.downloads);
    let left: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(WORK_FOLDER_PREFIX))
        .collect();
    assert!(left.is_empty(), "work folders left: {left:?}");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn an_evil_title_stays_in_the_package_folder() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    let before = files_under(h.data.path());
    h.engine.add_links(paste(page("/evil", None).as_str())).await.unwrap();
    let snap = settled(&mut h, 3).await;
    assert_eq!(snap.packages.len(), 1, "{:?}", snap.packages);
    let folder = PathBuf::from(&snap.packages[0].save_to);
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("all parts finished", all_finished).await;
    let new: Vec<PathBuf> = files_under(h.data.path())
        .into_iter()
        .filter(|f| !before.contains(f))
        .collect();
    assert_eq!(new.len(), 3, "{new:?}");
    for file in &new {
        assert_eq!(file.parent(), Some(folder.as_path()), "{}", file.display());
    }
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_page_that_cannot_be_read_stays_with_a_warning() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    let mut rx = h.engine.subscribe();
    let url = page("/gone", None).to_string();
    h.engine.add_links(paste(&url)).await.unwrap();
    let warning = wait_for(&mut rx, |e| {
        matches!(e, EngineEvent::Notice(Notice::Warning { text }) if text.contains("could not be read"))
    })
    .await;
    let EngineEvent::Notice(Notice::Warning { text }) = warning else { unreachable!() };
    assert!(text.starts_with(&url), "{text}");
    let snap = settled(&mut h, 1).await;
    let l = &snap.links[0];
    assert_eq!((&l.state, l.availability), (&LinkState::Queued, Availability::WebPage));
    assert_eq!(l.url, url);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn with_the_feature_off_the_tool_is_never_started() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    h.settings(|s| s.video.enabled = false).await;
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    h.engine.add_links(paste(page("/watch/a", Some(&log)).as_str())).await.unwrap();
    // Checked as any web link: nothing serves the port, so it is not online.
    let snap = settled(&mut h, 1).await;
    assert_ne!(snap.links[0].availability, Availability::Online);
    assert!(snap.packages.iter().all(|p| p.name != "Clip a"), "{:?}", snap.packages);
    assert!(!log.exists(), "the tool ran while video sites were off");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn switching_off_fails_queued_parts_with_a_reason() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    h.engine.add_links(paste(page("/watch/a", Some(&log)).as_str())).await.unwrap();
    settled(&mut h, 3).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    h.settings(|s| s.video.enabled = false).await;
    h.engine.start().await;
    let snap = h
        .until("all parts failed", |s| {
            s.links.len() == 3
                && s.links.iter().all(|l| matches!(&l.state, LinkState::Failed { .. }))
        })
        .await;
    for l in &snap.links {
        let LinkState::Failed { reason } = &l.state else { unreachable!() };
        assert!(reason.contains("Video sites are switched off"), "{reason}");
    }
    // The crawl asked the tool once; no download was ever started.
    let calls = log_lines(&log);
    assert!(!calls.is_empty());
    for call in &calls {
        let args = call["args"].as_array().unwrap();
        assert!(args.iter().any(|a| a == "--dump-single-json"), "{call}");
    }
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_cut_off_expansion_resumes_after_a_restart() {
    let h = harness().await;
    video_on(&h, three_parts()).await;
    let url = page("/watch/a", None);
    // The crawl waits before it asks the tool until the gate goes, after the kill.
    let gate = fault::hold_crawls(&url);
    h.engine.add_links(paste(url.as_str())).await.unwrap();
    // The engine saves the page link right after the paste; once the database has it,
    // the process is killed while the crawl is held.
    let deadline = Instant::now() + common::WAIT;
    while stored_links(&h) == 0 {
        assert!(Instant::now() < deadline, "the page link was never saved");
        tokio::time::sleep(STORE_POLL).await;
    }
    h.engine.abort_for_tests().await;
    drop(gate);
    let engine = h.reopen().await;
    let mut rx = engine.subscribe();
    let at_open = engine.snapshot().await;
    assert_eq!(at_open.links.len(), 1, "{:?}", at_open.links);
    assert_eq!(at_open.links[0].url, url.as_str());
    let snap = until_on(&engine, &mut rx, "the parts in their package", |s| {
        s.links.len() == 3
            && s.links.iter().all(|l| l.state != LinkState::Checking)
            && s.packages.iter().any(|p| p.name == "Clip a")
    })
    .await;
    assert_eq!(
        names_of(&snap, grabber_package(&snap, "Clip a")),
        ["Clip a.mp4", "Clip a.m4a", "Clip a.jpg"]
    );
    engine.shutdown().await;
}

#[tokio::test]
async fn auto_add_and_auto_start_reach_the_parts() {
    let mut h = harness().await;
    video_on(&h, three_parts()).await;
    h.settings(|s| s.grabber.auto_add = true).await;
    let req = AddLinksRequest {
        auto_start: true,
        ..paste(page("/watch/a", None).as_str())
    };
    h.engine.add_links(req).await.unwrap();
    let snap = h
        .until("three parts finished", |s| s.links.len() == 3 && all_finished(s))
        .await;
    assert!(snap
        .packages
        .iter()
        .all(|p| p.list == ListKind::Downloads && p.name == "Clip a"));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn crawls_keep_to_the_check_limits() {
    // Once with one check in all, once with one per host: either way the tool is asked
    // about one page at a time.
    for (parallel, per_host) in [(1, 8), (8, 1)] {
        let mut h = harness().await;
        video_on(&h, video_only()).await;
        h.settings(|s| {
            s.grabber.check_parallel = parallel;
            s.grabber.check_per_host = per_host;
        })
        .await;
        let busy = TempDir::new().unwrap();
        let encoded = utf8_percent_encode(&busy.path().to_string_lossy(), NON_ALPHANUMERIC).to_string();
        let pages: Vec<String> = ["a", "b", "c"]
            .iter()
            .map(|id| format!("{SITE}/watch/{id}?busy={encoded}&query_ms={OVERLAP_WINDOW_MS}"))
            .collect();
        h.engine.add_links(paste(&pages.join("\n"))).await.unwrap();
        let snap = settled(&mut h, pages.len()).await;
        assert!(
            snap.links.iter().all(|l| l.availability == Availability::Online),
            "{:?}",
            snap.links
        );
        assert!(
            !busy.path().join("overlap").exists(),
            "two crawls ran at once with {parallel} in all, {per_host} per host"
        );
        h.engine.shutdown().await;
    }
}

#[tokio::test]
async fn check_again_keeps_the_folder_of_the_pages_package() {
    let mut h = harness().await;
    video_on(&h, video_only()).await;
    // A full path where no tool is: the first crawl cannot run it.
    let missing = h.data.path().join("no-such-tool.exe");
    h.settings(|s| s.video.tool_path = missing.display().to_string()).await;
    let mine = h.data.path().join("mine");
    let req = AddLinksRequest {
        save_to: Some(mine.display().to_string()),
        ..paste(page("/watch/a", None).as_str())
    };
    h.engine.add_links(req).await.unwrap();
    let snap = h
        .until("the page kept", |s| {
            s.links.len() == 1 && s.links[0].availability == Availability::WebPage
        })
        .await;
    let page_link = snap.links[0].id;
    // The paste is long gone when the user fixes the tool and checks the page again.
    let tool = fake_tool().to_string_lossy().into_owned();
    h.settings(|s| s.video.tool_path = tool).await;
    h.engine
        .recheck(Selection { packages: vec![], links: vec![page_link] })
        .await;
    let snap = h
        .until("the part in place of the page", |s| {
            s.links.len() == 1 && s.links[0].id != page_link && s.links[0].state != LinkState::Checking
        })
        .await;
    let p = grabber_package(&snap, "Clip a");
    assert_eq!(p.save_to, mine.display().to_string());
    assert_eq!(names_of(&snap, p), ["Clip a.mp4"]);
    h.engine.shutdown().await;
}

/// Steps of a download slow enough to be running when the settings change under it.
const SLOW_STEPS: u64 = 200;
const SLOW_STEP_MS: u64 = 50;
/// After the tool was ended, its heartbeat child's file is looked at this long apart.
const HEARTBEAT_CHECKS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(600)];
const HEARTBEAT_FILE: &str = "heartbeat.txt";

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// The heartbeat child in `dir` is gone: its file does not grow any more.
async fn assert_heartbeat_stopped(dir: &Path) {
    let heartbeat = dir.join(HEARTBEAT_FILE);
    let before = file_len(&heartbeat);
    let start = Instant::now();
    for check in HEARTBEAT_CHECKS {
        tokio::time::sleep(check.saturating_sub(start.elapsed())).await;
        assert_eq!(file_len(&heartbeat), before, "the tool still runs after {check:?}");
    }
}

#[tokio::test]
async fn settings_that_drop_a_running_video_stop_its_tool_now() {
    // Video sites switched off, and the video's host taken off the list: either way the
    // running tool (and the child it started) ends at once, and the part fails with why.
    let changes: [fn(&mut Settings); 2] = [
        |s| s.video.enabled = false,
        |s| s.video.hosts = vec!["other.example".into()],
    ];
    for change in changes {
        let mut h = harness().await;
        video_on(&h, video_only()).await;
        let beat = TempDir::new().unwrap();
        let encoded = utf8_percent_encode(&beat.path().to_string_lossy(), NON_ALPHANUMERIC).to_string();
        let raw = format!(
            "{SITE}/watch/a?steps={SLOW_STEPS}&step_ms={SLOW_STEP_MS}&child=1&beat_dir={encoded}"
        );
        h.engine.add_links(paste(&raw)).await.unwrap();
        h.until("the part in place of the page", |s| {
            s.links.len() == 1 && s.links[0].url.contains('#') && s.links[0].state != LinkState::Checking
        })
        .await;
        h.engine.confirm(Selection::default()).await.unwrap();
        h.engine.start().await;
        let heartbeat = beat.path().join(HEARTBEAT_FILE);
        let deadline = Instant::now() + common::WAIT;
        while file_len(&heartbeat) == 0 {
            assert!(Instant::now() < deadline, "the tool's child never started");
            tokio::time::sleep(STORE_POLL).await;
        }
        h.settings(change).await;
        assert_heartbeat_stopped(beat.path()).await;
        let snap = h
            .until("the part failed", |s| matches!(&s.links[0].state, LinkState::Failed { .. }))
            .await;
        let LinkState::Failed { reason } = &snap.links[0].state else { unreachable!() };
        assert!(reason.contains("Video sites are switched off"), "{reason}");
        h.engine.shutdown().await;
    }
}

/// Downloads the video part of `/split` (offered only as separate picture and sound) in
/// `h`; the part's final state and the fake tool's download call.
async fn download_split(h: &mut Harness, log: &Path) -> (LinkState, Vec<String>) {
    video_on(h, video_only()).await;
    h.engine.add_links(paste(page("/split", Some(log)).as_str())).await.unwrap();
    h.until("the part in place of the page", |s| {
        s.links.len() == 1 && s.links[0].url.contains('#') && s.links[0].state != LinkState::Checking
    })
    .await;
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    let snap = h
        .until("the part ended", |s| {
            matches!(s.links[0].state, LinkState::Finished | LinkState::Failed { .. })
        })
        .await;
    let calls = log_lines(log);
    // The crawl's question, then the download.
    assert_eq!(calls.len(), 2, "{calls:?}");
    (snap.links[0].state.clone(), args_of(&calls[1]))
}

#[tokio::test]
async fn a_split_video_downloads_with_ffmpeg_found_on_the_path() {
    let ffmpeg = FfmpegFolder::new();
    let mut h =
        harness_with_registry(Registry::with_builtin_search_path(ffmpeg.path_var.clone())).await;
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let (state, args) = download_split(&mut h, &log).await;
    assert_eq!(state, LinkState::Finished);
    assert!(h.downloads.join("Clip split.mp4").is_file());
    let found = ffmpeg.file.to_string_lossy();
    assert_eq!(option_value(&args, "--ffmpeg-location"), Some(found.as_ref()));
    assert_eq!(option_value(&args, "-f"), Some("bv*+ba/b"));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_split_video_without_ffmpeg_fails_with_why() {
    let mut h = harness().await;
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    let (state, args) = download_split(&mut h, &log).await;
    assert_eq!(state, LinkState::Failed { reason: NEEDS_FFMPEG.into() });
    assert_eq!(option_value(&args, "--ffmpeg-location"), None);
    assert_eq!(option_value(&args, "-f"), Some("b"));
    h.engine.shutdown().await;
}

/// A proxy entry at `port` on this machine, switched on, with `username` if given.
fn proxy_entry(port: u16, username: Option<&str>) -> ProxyEntry {
    ProxyEntry {
        id: 0,
        enabled: true,
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port,
        username: username.map(Into::into),
    }
}

#[tokio::test]
async fn the_engine_hands_its_proxy_to_the_tool() {
    // Only answers the engine's reachability probe; the fake tool never connects.
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = proxy.local_addr().unwrap().port();
    let mut h = harness().await;
    video_on(&h, video_only()).await;
    h.settings(|s| s.connection.proxies = vec![proxy_entry(port, None)]).await;
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    h.engine.add_links(paste(page("/watch/a", Some(&log)).as_str())).await.unwrap();
    h.until("the part in place of the page", |s| {
        s.links.len() == 1 && s.links[0].url.contains('#') && s.links[0].state != LinkState::Checking
    })
    .await;
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("the part finished", all_finished).await;
    let calls = log_lines(&log);
    let expected = format!("http://127.0.0.1:{port}");
    // The crawl's question and the download, both through the proxy.
    assert_eq!(calls.len(), 2, "{calls:?}");
    for call in &calls {
        let args = args_of(call);
        assert_eq!(args[..3], ["--ignore-config", "--proxy", expected.as_str()], "{call}");
        assert_eq!(args[args.len() - 2], "--", "{call}");
    }
    h.engine.shutdown().await;
}

#[tokio::test]
async fn the_engine_runs_no_tool_through_a_proxy_with_a_login() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = proxy.local_addr().unwrap().port();
    let mut h = harness().await;
    video_on(&h, video_only()).await;
    // A part found while no proxy was on, then a proxy with a login switched on.
    let tmp = TempDir::new().unwrap();
    let log = tmp.path().join("calls.log");
    h.engine.add_links(paste(page("/watch/a", Some(&log)).as_str())).await.unwrap();
    h.until("the part in place of the page", |s| {
        s.links.len() == 1 && s.links[0].url.contains('#') && s.links[0].state != LinkState::Checking
    })
    .await;
    assert_eq!(log_lines(&log).len(), 1);
    h.settings(|s| s.connection.proxies = vec![proxy_entry(port, Some("me"))]).await;
    // A new page is not read: the warning says why.
    let mut rx = h.engine.subscribe();
    let other = tmp.path().join("other.log");
    let url = page("/watch/b", Some(&other)).to_string();
    h.engine.add_links(paste(&url)).await.unwrap();
    let warning = wait_for(&mut rx, |e| {
        matches!(e, EngineEvent::Notice(Notice::Warning { text }) if text.contains(PROXY_NEEDS_LOGIN))
    })
    .await;
    assert!(matches!(warning, EngineEvent::Notice(_)));
    // The part fails with the same reason instead of starting the tool.
    let part = h.engine.snapshot().await.links.iter().find(|l| l.url.contains('#')).unwrap().id;
    h.engine.confirm(Selection { packages: vec![], links: vec![part] }).await.unwrap();
    h.engine.start().await;
    let snap = h
        .until("the part failed", |s| {
            s.links.iter().any(|l| l.id == part && matches!(l.state, LinkState::Failed { .. }))
        })
        .await;
    let l = snap.links.iter().find(|l| l.id == part).unwrap();
    assert_eq!(l.state, LinkState::Failed { reason: PROXY_NEEDS_LOGIN.into() });
    assert_eq!(log_lines(&log).len(), 1, "the tool ran with a proxy that needs a login");
    assert!(!other.exists(), "the tool ran with a proxy that needs a login");
    h.engine.shutdown().await;
}
