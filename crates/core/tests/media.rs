//! The video plugin (`tool_media`) on its own against the fake tool (`ferrofetch-faketool`):
//! crawling a page into part links, checking parts, building the download job, and that
//! nothing runs while video sites are off. Nothing here reaches the internet: the fake
//! tool only looks at its arguments and URL, and the URLs point at a port nobody serves.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ferrofetch_core::plugins::tool_media::{download_args, LIVE_NOT_SUPPORTED};
use ferrofetch_core::plugins::{
    HostPlugin, PluginContext, PluginError, Resolved, ToolJob, ToolMedia, ToolSlot, FEATURE_OFF,
};
use ferrofetch_shared::links::{with_media_part, MediaPart};
use ferrofetch_shared::{Availability, Settings, VideoParts};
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

fn plugin(settings: &Settings) -> ToolMedia {
    let plugin = ToolMedia::new();
    plugin.settings_changed(settings);
    plugin
}

fn cx(download: Option<ToolSlot>) -> PluginContext {
    PluginContext {
        client: reqwest::Client::new(),
        basic_auth: None,
        download,
    }
}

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
        args: download_args(&s.video, &MediaPart::Audio, &link, &slot),
        dir: slot.dir.clone(),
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
