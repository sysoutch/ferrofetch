//! Running an external program as a transfer, against the fake tool (`ferrofetch-faketool`):
//! the runner on its own, then tool links going through the engine like any download.
//! Nothing here reaches the internet: the fake tool only looks at its arguments and URL.

mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::{harness_with_registry, link_in, links, state_of, until_on, until_polled, Harness};
use ferrofetch_core::plugins::{
    CheckResult, DirectHttp, HostPlugin, HostRules, PluginContext, PluginError, Registry,
    Resolved, ToolJob,
};
use ferrofetch_core::transfer::tool::{run_tool, tool_work_dir, ToolCommand, PROGRESS_TEMPLATE};
use ferrofetch_core::{fault, ProgressSink, TransferError};
use ferrofetch_shared::links::media_part;
use ferrofetch_shared::{
    Availability, EngineEvent, LinkId, LinkInfo, LinkPatch, LinkState, Notice, PackagePatch,
    RemoveMode, Snapshot,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;
use tokio_util::sync::CancellationToken;
use url::Url;

/// How long the tool may stay silent in the tests that do not test exactly that.
const STALL: Duration = Duration::from_secs(5);
/// Longest any wait for something the tool does may take before the test fails.
const WAIT: Duration = Duration::from_secs(15);
/// Generous bound for ending the tool after a cancel or a stall.
const ENDS_WITHIN: Duration = Duration::from_secs(2);
/// After the tool was ended, its heartbeat child's file is looked at this long apart.
const HEARTBEAT_CHECKS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(600)];
/// A stall long enough that a run ending by it is plainly told apart from one that ends
/// on its own.
const LONG_STALL: Duration = Duration::from_secs(30);
/// Generous bound for a whole short download, start to finish.
const SHORT_RUN: Duration = Duration::from_secs(5);
const LINK: LinkId = LinkId(1);
const LINK_NAME: &str = "Clip a.mp4";

/// The fake tool, built with this crate's `test-util` feature.
fn fake_tool() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ferrofetch-faketool"))
}

/// A download of `url` into `dir`, with the options the engine gives the tool.
fn cmd(dir: &Path, url: &str) -> ToolCommand {
    let args = [
        "--ignore-config",
        "--newline",
        "--progress-template",
        PROGRESS_TEMPLATE,
        "-P",
        &dir.to_string_lossy(),
        "-o",
        "media.%(ext)s",
        "-f",
        "b",
        "--",
        url,
    ];
    ToolCommand {
        program: fake_tool(),
        args: args.iter().map(|a| a.to_string()).collect(),
        dir: dir.to_path_buf(),
        unavailable_format_reason: None,
    }
}

/// A package folder with the link's target and its work folder in it.
struct Setup {
    _tmp: TempDir,
    folder: PathBuf,
    target: PathBuf,
    work: PathBuf,
}

fn setup() -> Setup {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("pkg");
    std::fs::create_dir_all(&folder).unwrap();
    let target = folder.join(LINK_NAME);
    let work = tool_work_dir(&target, LINK);
    Setup {
        _tmp: tmp,
        folder,
        target,
        work,
    }
}

/// `http://h.test/watch/a?<query>` with `log=<path>` when given.
fn url(query: &str, log: Option<&Path>) -> String {
    let mut url = format!("http://h.test/watch/a?{query}");
    if let Some(log) = log {
        url.push_str(&format!("&log={}", encoded(log)));
    }
    url
}

/// `path` as a query value.
fn encoded(path: &Path) -> String {
    utf8_percent_encode(&path.to_string_lossy(), NON_ALPHANUMERIC).to_string()
}

#[derive(Default)]
struct RecordingSink {
    loaded: Mutex<Vec<u64>>,
    totals: Mutex<Vec<Option<u64>>>,
    connections: Mutex<Vec<u8>>,
}

impl ProgressSink for RecordingSink {
    fn add(&self, _bytes: u64) {
        panic!("the tool reports whole counts, never added bytes");
    }
    fn set_total(&self, total: Option<u64>) {
        self.totals.lock().unwrap().push(total);
    }
    fn set_connections(&self, n: u8) {
        self.connections.lock().unwrap().push(n);
    }
    fn set_loaded(&self, bytes: u64) {
        self.loaded.lock().unwrap().push(bytes);
    }
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Waits until `done` holds, failing the test after `WAIT`.
async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The heartbeat child is gone: its file does not grow any more.
async fn assert_heartbeat_stopped(work: &Path) {
    let heartbeat = work.join("heartbeat.txt");
    assert!(heartbeat.exists(), "the child never started");
    let before = file_len(&heartbeat);
    let start = Instant::now();
    for check in HEARTBEAT_CHECKS {
        tokio::time::sleep(check.saturating_sub(start.elapsed())).await;
        assert_eq!(
            file_len(&heartbeat),
            before,
            "the child still runs after {check:?}"
        );
    }
}

#[test]
fn fake_tool_answers_version_and_refuses_unknown_options() {
    let version = Command::new(fake_tool()).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        "2026.01.01-fake"
    );

    let unknown = Command::new(fake_tool())
        .args(["--exec", "x", "--", "http://h.test/watch/a"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("fake tool: unknown option --exec"));

    let query = Command::new(fake_tool())
        .args([
            "--ignore-config",
            "--dump-single-json",
            "--",
            "http://h.test/watch/a",
        ])
        .output()
        .unwrap();
    assert!(query.status.success());
    let doc: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
    assert_eq!(doc["title"], "Clip a");
    assert_eq!(doc["webpage_url"], "http://h.test/watch/a");
}

#[tokio::test]
async fn tool_writes_the_file_and_reports_progress() {
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    let got = run_tool(
        &cmd(&s.work, &url("size=400000", None)),
        &s.target,
        sink.clone(),
        CancellationToken::new(),
        STALL,
    )
    .await;
    assert_eq!(got, Ok(s.folder.join(LINK_NAME)));
    assert_eq!(file_len(&s.target), 400_000);
    let loaded = sink.loaded.lock().unwrap().clone();
    assert!(loaded.len() > 2, "{loaded:?}");
    assert!(loaded.windows(2).all(|w| w[0] <= w[1]), "{loaded:?}");
    assert!(loaded.windows(2).any(|w| w[0] < w[1]), "{loaded:?}");
    assert_eq!(loaded.last(), Some(&400_000));
    assert_eq!(sink.totals.lock().unwrap().last(), Some(&Some(400_000)));
    assert_eq!(sink.connections.lock().unwrap().last(), Some(&0));
    assert!(!s.work.exists(), "the work folder was left behind");
}

#[tokio::test]
async fn cancel_ends_the_whole_process_tree_and_keeps_the_partial_file() {
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    let cancel = CancellationToken::new();
    let run = {
        let (cmd, target, sink, cancel) = (
            cmd(&s.work, &url("child=1&hang=1", None)),
            s.target.clone(),
            sink.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move { run_tool(&cmd, &target, sink, cancel, STALL).await })
    };
    wait_until("the first progress", || {
        !sink.loaded.lock().unwrap().is_empty()
    })
    .await;
    wait_until("the child's first heartbeat", || {
        s.work.join("heartbeat.txt").exists()
    })
    .await;
    let cancelled_at = Instant::now();
    cancel.cancel();
    let got = tokio::time::timeout(ENDS_WITHIN, run)
        .await
        .expect("the cancel took too long")
        .unwrap();
    assert!(cancelled_at.elapsed() < ENDS_WITHIN);
    assert_eq!(got, Err(TransferError::Cancelled));
    assert_heartbeat_stopped(&s.work).await;
    assert!(s.work.join("media.mp4.part").exists());
    assert_eq!(sink.connections.lock().unwrap().last(), Some(&0));
}

#[tokio::test]
async fn a_second_run_continues_the_partial_file() {
    let s = setup();
    let log = s.folder.join("calls.log");
    let half = 200_000;
    let command = cmd(
        &s.work,
        &url(&format!("size=400000&exit_at={half}"), Some(&log)),
    );
    let sink = Arc::new(RecordingSink::default());
    let first = run_tool(
        &command,
        &s.target,
        sink.clone(),
        CancellationToken::new(),
        STALL,
    )
    .await;
    assert!(matches!(first, Err(TransferError::Network(_))), "{first:?}");
    assert!(s.work.join("media.mp4.part").exists());
    let second = run_tool(&command, &s.target, sink, CancellationToken::new(), STALL).await;
    assert_eq!(second, Ok(s.target.clone()));
    assert_eq!(file_len(&s.target), 400_000);
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[1]["resumed_from"].as_u64().unwrap() >= half,
        "{:?}",
        lines[1]
    );
}

#[tokio::test]
async fn the_tools_error_is_the_failure() {
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    let forbidden = run_tool(
        &cmd(&s.work, &url("fail=403", None)),
        &s.target,
        sink.clone(),
        CancellationToken::new(),
        STALL,
    )
    .await;
    assert_eq!(forbidden, Err(TransferError::Http(403)));
    let gone = run_tool(
        &cmd(&s.work, "http://h.test/gone"),
        &s.target,
        sink.clone(),
        CancellationToken::new(),
        STALL,
    )
    .await;
    assert_eq!(
        gone,
        Err(TransferError::Host("[fake] gone: Video unavailable".into()))
    );
    assert_eq!(sink.connections.lock().unwrap().last(), Some(&0));
}

#[tokio::test]
async fn a_missing_format_reads_as_the_commands_own_reason() {
    const WHY: &str = "Needs ffmpeg.";
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    // `/split` offers no single file with picture and sound, which `-f b` asks for.
    let split = "http://h.test/split";
    let run = |reason: Option<&str>| {
        let cmd = ToolCommand {
            unavailable_format_reason: reason.map(str::to_string),
            ..cmd(&s.work, split)
        };
        let (target, sink) = (s.target.clone(), sink.clone());
        async move { run_tool(&cmd, &target, sink, CancellationToken::new(), STALL).await }
    };
    assert_eq!(run(Some(WHY)).await, Err(TransferError::Host(WHY.into())));
    let Err(TransferError::Host(own)) = run(None).await else {
        panic!("not the tool's own words")
    };
    assert!(own.contains("Requested format is not available"), "{own}");
}

#[tokio::test]
async fn a_process_the_tool_leaves_behind_is_ended_when_it_finishes() {
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    let started = Instant::now();
    let got = run_tool(
        &cmd(
            &s.work,
            &format!(
                "{}&beat_dir={}",
                url("size=1000&child=1", None),
                encoded(&s.folder)
            ),
        ),
        &s.target,
        sink,
        CancellationToken::new(),
        LONG_STALL,
    )
    .await;
    assert!(
        started.elapsed() < SHORT_RUN,
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(got, Ok(s.target.clone()));
    assert!(!s.work.exists());
    assert_heartbeat_stopped(&s.folder).await;
}

#[tokio::test]
async fn a_silent_tool_is_ended() {
    let s = setup();
    let sink = Arc::new(RecordingSink::default());
    let started = Instant::now();
    let got = run_tool(
        &cmd(&s.work, &url("hang=1&child=1", None)),
        &s.target,
        sink.clone(),
        CancellationToken::new(),
        Duration::from_millis(300),
    )
    .await;
    assert!(
        started.elapsed() < ENDS_WITHIN,
        "took {:?}",
        started.elapsed()
    );
    assert!(matches!(got, Err(TransferError::Network(_))), "{got:?}");
    assert_heartbeat_stopped(&s.work).await;
    assert_eq!(sink.connections.lock().unwrap().last(), Some(&0));
}

#[tokio::test]
async fn a_long_merge_that_only_talks_on_stderr_is_not_a_stall() {
    let s = setup();
    let stall = Duration::from_millis(300);
    // Three times the stall without a progress line, only error-output lines.
    let got = run_tool(
        &cmd(&s.work, &url("size=1000&merge_ms=900", None)),
        &s.target,
        Arc::new(RecordingSink::default()),
        CancellationToken::new(),
        stall,
    )
    .await;
    assert_eq!(got, Ok(s.target.clone()));
    assert_eq!(file_len(&s.target), 1000);
}

#[tokio::test]
async fn a_relative_program_is_refused_before_anything_starts() {
    let s = setup();
    let mut command = cmd(&s.work, &url("size=1000", None));
    command.program = PathBuf::from("ferrofetch-faketool");
    let got = run_tool(
        &command,
        &s.target,
        Arc::new(RecordingSink::default()),
        CancellationToken::new(),
        STALL,
    )
    .await;
    assert!(matches!(got, Err(TransferError::Unsupported(_))), "{got:?}");
    assert!(!s.work.exists());
}

#[tokio::test]
async fn a_taken_name_gets_the_next_free_one() {
    let s = setup();
    std::fs::write(&s.target, b"already here").unwrap();
    let got = run_tool(
        &cmd(&s.work, &url("size=1000", None)),
        &s.target,
        Arc::new(RecordingSink::default()),
        CancellationToken::new(),
        STALL,
    )
    .await;
    let path = got.unwrap();
    assert!(path.ends_with("Clip a (2).mp4"), "{path:?}");
    assert_eq!(file_len(&path), 1000);
    assert_eq!(std::fs::read(&s.target).unwrap(), b"already here");
}

// ------------------------------------------------------------ tool links in the engine

/// The host whose links the fake plugin downloads with the fake tool.
const TOOL_HOST: &str = "tool.test";
/// The name the fake plugin's check gives a link whose URL names none (`name=`).
const CLIP_NAME: &str = "Clip.mp4";
/// The fake tool's partial file in the work folder, for `-o media.%(ext)s` and `-f b`.
const TOOL_PART: &str = "media.mp4.part";
/// Long enough without a heartbeat (the child beats every 50 ms) to know it is gone.
const QUIET: Duration = Duration::from_millis(400);
/// A link that takes the fake tool a few seconds: time to stop, pause or move it.
const SLOW: &str = "size=400000&steps=20&step_ms=150";

/// What the fake plugin answers when asked how a link is downloaded.
#[derive(Clone, Copy)]
enum Answer {
    /// The tool, in the work folder the engine gave, best format.
    Normal,
    /// The same, but with the package folder as the tool's folder: outside its own.
    OutsideItsFolder,
    /// The tool asked for audio only, which it saves as `.m4a`.
    AudioOnly,
}

/// Downloads `tool.test` links with the fake tool. Also takes part links, so a test can
/// add one before the plugin is gone (video sites switched off).
struct FakeToolPlugin {
    answer: Answer,
}

#[async_trait]
impl HostPlugin for FakeToolPlugin {
    fn id(&self) -> &'static str {
        "fake-tool"
    }
    fn handles(&self, url: &Url) -> bool {
        url.host_str() == Some(TOOL_HOST) || media_part(url).is_some()
    }
    fn rules(&self, _host: &str) -> HostRules {
        HostRules::default()
    }
    async fn crawl(&self, _cx: &PluginContext, _url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(Vec::new())
    }
    async fn check(&self, _cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        let name = url
            .query_pairs()
            .find(|(k, _)| k == "name")
            .map_or_else(|| CLIP_NAME.to_string(), |(_, v)| v.into_owned());
        Ok(CheckResult {
            name,
            size: None,
            availability: Availability::Online,
            resumable: None,
            checksum: None,
        })
    }
    async fn resolve(
        &self,
        cx: &PluginContext,
        url: &Url,
        _answer: Option<String>,
    ) -> Result<Resolved, PluginError> {
        let slot = cx
            .download
            .as_ref()
            .ok_or_else(|| PluginError::Failed("no download slot".into()))?;
        let dir = match self.answer {
            Answer::OutsideItsFolder => slot.dir.parent().unwrap().to_path_buf(),
            Answer::Normal | Answer::AudioOnly => slot.dir.clone(),
        };
        let format = match self.answer {
            Answer::AudioOnly => "ba",
            Answer::Normal | Answer::OutsideItsFolder => "b",
        };
        let mut args: Vec<String> = [
            "--ignore-config",
            "--newline",
            "--progress-template",
            PROGRESS_TEMPLATE,
            "-P",
            &dir.to_string_lossy(),
            "-o",
            "media.%(ext)s",
        ]
        .iter()
        .map(|a| a.to_string())
        .collect();
        if let Some(rate) = slot.rate_limit_bps {
            args.extend(["--limit-rate".to_string(), rate.to_string()]);
        }
        args.extend(["-f", format, "--", url.as_str()].iter().map(|a| a.to_string()));
        Ok(Resolved::Tool(ToolJob {
            program: fake_tool(),
            args,
            dir,
            unavailable_format_reason: None,
        }))
    }
}

/// An engine that downloads `tool.test` links with the fake tool, everything else by HTTP.
async fn tool_harness(answer: Answer) -> Harness {
    let plugins: Vec<Arc<dyn HostPlugin>> =
        vec![Arc::new(FakeToolPlugin { answer }), Arc::new(DirectHttp)];
    harness_with_registry(Registry::with(plugins)).await
}

/// `http://tool.test/watch/a?<query>`.
fn tool_link(query: &str) -> String {
    format!("http://{TOOL_HOST}/watch/a?{query}")
}

/// Adds `tool_link(query)` as the package `package`, straight to the Downloads list.
async fn add_tool(h: &Harness, package: &str, query: &str) -> LinkInfo {
    h.add(package, &[tool_link(query)]).await.1.remove(0)
}

/// Where the tool runs for `link` named `name` in the default package folder.
fn work_of(h: &Harness, name: &str, link: LinkId) -> PathBuf {
    tool_work_dir(&h.target(name), link)
}

/// The query part that makes the fake tool record each call in `log`.
fn log_param(log: &Path) -> String {
    format!("log={}", encoded(log))
}

/// The query part that starts the heartbeat child, beating into `dir`.
fn child_param(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    format!("child=1&beat_dir={}", encoded(dir))
}

/// Every call the fake tool recorded in `log`; none when it never ran.
fn log_lines(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .map(|text| text.lines().map(|l| serde_json::from_str(l).unwrap()).collect())
        .unwrap_or_default()
}

/// Whether one recorded call passed `--limit-rate <rate>`.
fn passed_rate(call: &Value, rate: &str) -> bool {
    let args: Vec<&str> = call["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    args.windows(2).any(|w| w == ["--limit-rate", rate])
}

/// Waits until the tool has written part of the link's file and, with `beats`, its child
/// has started: the tool is well under way.
async fn wait_under_way(h: &Harness, work: &Path, beats: Option<&Path>) {
    let part = work.join(TOOL_PART);
    let beat = beats.map(|b| b.join("heartbeat.txt"));
    until_polled(&h.engine, "the tool under way", |_| {
        file_len(&part) > 0 && beat.as_ref().is_none_or(|b| b.exists())
    })
    .await;
}

/// Waits until the heartbeat in `dir` stops growing: the tool's child has been ended.
async fn wait_heartbeat_stops(dir: &Path) {
    let beat = dir.join("heartbeat.txt");
    let start = Instant::now();
    loop {
        let before = file_len(&beat);
        tokio::time::sleep(QUIET).await;
        if file_len(&beat) == before {
            return;
        }
        assert!(start.elapsed() < WAIT, "the tool's child still runs");
    }
}

/// The next event, skipping a lag; fails after `WAIT`.
async fn next_event(rx: &mut Receiver<EngineEvent>, deadline: Instant) -> EngineEvent {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Ok(e)) => return e,
            Ok(Err(RecvError::Lagged(_))) => {}
            Ok(Err(RecvError::Closed)) => panic!("event stream closed"),
            Err(_) => panic!("timed out waiting for an event"),
        }
    }
}

fn is_state(snap: &Snapshot, id: LinkId, f: impl Fn(&LinkState) -> bool) -> bool {
    f(&state_of(snap, id))
}

#[tokio::test]
async fn a_tool_link_downloads_with_normal_progress() {
    let mut h = tool_harness(Answer::Normal).await;
    let size = 400_000;
    let link = add_tool(&h, "clip", &format!("size={size}&steps=10&step_ms=150")).await;
    assert_eq!(link.name, CLIP_NAME);
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let deadline = Instant::now() + WAIT;
    let mut ticks = Vec::new();
    loop {
        match next_event(&mut rx, deadline).await {
            EngineEvent::Progress(all) => {
                ticks.extend(all.into_iter().filter(|t| t.id == link.id));
            }
            EngineEvent::Notice(Notice::PackageFinished { name }) => {
                assert_eq!(name, "clip");
                break;
            }
            _ => {}
        }
    }
    let loaded: Vec<u64> = ticks.iter().map(|t| t.bytes_loaded).collect();
    assert!(loaded.windows(2).all(|w| w[0] <= w[1]), "{loaded:?}");
    assert!(loaded.windows(2).any(|w| w[0] < w[1]), "{loaded:?}");
    assert!(ticks.iter().any(|t| t.connections == 1 && t.bytes_loaded > 0), "{ticks:?}");
    let snap = h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    let done = link_in(&snap, link.id);
    assert_eq!(done.size, Some(size));
    assert_eq!(done.bytes_loaded, size);
    assert_eq!(done.connections, 0);
    assert_eq!(file_len(&h.target(CLIP_NAME)), size);
    assert!(!work_of(&h, CLIP_NAME, link.id).exists());
}

#[tokio::test]
async fn tool_links_count_against_the_slots() {
    let h = tool_harness(Answer::Normal).await;
    h.settings(|s| {
        s.general.max_downloads = 2;
        s.general.max_per_host = 2;
    })
    .await;
    let urls: Vec<String> = (1..=4)
        .map(|i| tool_link(&format!("name=c{i}.mp4&size=200000&steps=10&step_ms=80")))
        .collect();
    let (_, added) = h.add("four", &urls).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut states: HashMap<LinkId, LinkState> = HashMap::new();
    let mut most = 0;
    let deadline = Instant::now() + WAIT;
    while !added.iter().all(|l| states.get(&l.id) == Some(&LinkState::Finished)) {
        if let EngineEvent::LinksUpserted(changed) = next_event(&mut rx, deadline).await {
            for l in changed {
                states.insert(l.id, l.state);
            }
            let downloading = states.values().filter(|s| **s == LinkState::Downloading).count();
            most = most.max(downloading);
            assert!(downloading <= 2, "{states:?}");
        }
    }
    assert_eq!(most, 2);
    for i in 1..=4 {
        assert_eq!(file_len(&h.target(&format!("c{i}.mp4"))), 200_000);
    }
}

#[tokio::test]
async fn stop_ends_the_process_and_start_resumes() {
    let mut h = tool_harness(Answer::Normal).await;
    let (beats, log) = (h.data.path().join("beats"), h.data.path().join("calls.log"));
    let query = format!("{SLOW}&{}&{}", child_param(&beats), log_param(&log));
    let link = add_tool(&h, "clip", &query).await;
    h.engine.start().await;
    wait_under_way(&h, &work_of(&h, CLIP_NAME, link.id), Some(&beats)).await;
    h.engine.stop().await;
    assert_heartbeat_stopped(&beats).await;
    assert_eq!(state_of(&h.engine.snapshot().await, link.id), LinkState::Queued);
    assert_eq!(log_lines(&log).len(), 1);

    h.engine.start().await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    let calls = log_lines(&log);
    assert_eq!(calls.len(), 2);
    assert!(calls[1]["resumed_from"].as_u64().unwrap() > 0, "{:?}", calls[1]);
    assert_eq!(file_len(&h.target(CLIP_NAME)), 400_000);
    wait_heartbeat_stops(&beats).await;
}

#[tokio::test]
async fn pause_ends_the_process_and_resume_continues() {
    let mut h = tool_harness(Answer::Normal).await;
    let (beats, log) = (h.data.path().join("beats"), h.data.path().join("calls.log"));
    let query = format!("{SLOW}&{}&{}", child_param(&beats), log_param(&log));
    let link = add_tool(&h, "clip", &query).await;
    let work = work_of(&h, CLIP_NAME, link.id);
    h.engine.start().await;
    wait_under_way(&h, &work, Some(&beats)).await;
    h.engine.set_paused(true).await;
    wait_heartbeat_stops(&beats).await;
    let part = file_len(&work.join(TOOL_PART));
    tokio::time::sleep(QUIET).await;
    // Paused, the link keeps its slot and its state, and nothing runs for it.
    assert_eq!(state_of(&h.engine.snapshot().await, link.id), LinkState::Downloading);
    assert_eq!(file_len(&work.join(TOOL_PART)), part);
    assert_eq!(log_lines(&log).len(), 1);

    h.engine.set_paused(false).await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    let calls = log_lines(&log);
    assert_eq!(calls.len(), 2);
    assert!(calls[1]["resumed_from"].as_u64().unwrap() > 0, "{:?}", calls[1]);
    assert_eq!(file_len(&h.target(CLIP_NAME)), 400_000);
    wait_heartbeat_stops(&beats).await;
}

#[tokio::test]
async fn stop_items_and_force_start_work_on_a_tool_link() {
    let mut h = tool_harness(Answer::Normal).await;
    let beats = h.data.path().join("beats");
    let link = add_tool(&h, "clip", &format!("{SLOW}&{}", child_param(&beats))).await;
    h.engine.start().await;
    wait_under_way(&h, &work_of(&h, CLIP_NAME, link.id), Some(&beats)).await;
    h.engine.stop_items(links(&[&link])).await;
    assert_eq!(state_of(&h.engine.snapshot().await, link.id), LinkState::Stopped);
    assert_heartbeat_stopped(&beats).await;

    h.engine.force_start(links(&[&link])).await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    assert_eq!(file_len(&h.target(CLIP_NAME)), 400_000);
    wait_heartbeat_stops(&beats).await;
}

#[tokio::test]
async fn a_failing_tool_retries_then_fails_with_its_reason() {
    let h = tool_harness(Answer::Normal).await;
    h.settings(|s| s.general.max_retries = 3).await;
    let (log_a, log_b) = (h.data.path().join("a.log"), h.data.path().join("b.log"));
    let reset = tool_link(&format!(
        "name=a.mp4&size=400000&steps=8&step_ms=50&exit_at=200000&{}",
        log_param(&log_a)
    ));
    let forbidden = tool_link(&format!("name=b.mp4&fail=403&{}", log_param(&log_b)));
    let (_, added) = h.add("two", &[reset, forbidden]).await;
    let (a, b) = (added[0].id, added[1].id);
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut waited: Vec<LinkId> = Vec::new();
    let deadline = Instant::now() + WAIT;
    loop {
        if let EngineEvent::LinksUpserted(changed) = next_event(&mut rx, deadline).await {
            waited.extend(
                changed
                    .iter()
                    .filter(|l| matches!(l.state, LinkState::Waiting { .. }))
                    .map(|l| l.id),
            );
        }
        let snap = h.engine.snapshot().await;
        let a_done = state_of(&snap, a) == LinkState::Finished;
        if a_done && is_state(&snap, b, |s| matches!(s, LinkState::Failed { .. })) {
            break;
        }
    }
    assert!(waited.contains(&a), "the reset connection was not retried");
    assert!(!waited.contains(&b), "a refusal was retried");
    let LinkState::Failed { reason } = state_of(&h.engine.snapshot().await, b) else {
        unreachable!("b failed above")
    };
    assert!(reason.contains("403"), "{reason}");
    assert_eq!(log_lines(&log_b).len(), 1);
    let calls = log_lines(&log_a);
    assert_eq!(calls.len(), 2);
    assert!(calls[1]["resumed_from"].as_u64().unwrap() >= 200_000, "{:?}", calls[1]);
    assert_eq!(file_len(&h.target("a.mp4")), 400_000);
}

#[tokio::test]
async fn removing_a_link_deletes_its_work_folder() {
    let h = tool_harness(Answer::Normal).await;
    let beats = h.data.path().join("beats");
    let link = add_tool(&h, "clip", &format!("{SLOW}&{}", child_param(&beats))).await;
    let work = work_of(&h, CLIP_NAME, link.id);
    h.engine.start().await;
    wait_under_way(&h, &work, Some(&beats)).await;
    h.engine.remove(links(&[&link]), RemoveMode::ListOnly).await;
    assert!(!work.exists(), "the work folder was left behind");
    assert_heartbeat_stopped(&beats).await;
}

#[tokio::test]
async fn reset_deletes_the_work_folder_and_starts_over() {
    let mut h = tool_harness(Answer::Normal).await;
    let log = h.data.path().join("calls.log");
    let link = add_tool(&h, "clip", &format!("{SLOW}&{}", log_param(&log))).await;
    h.engine.start().await;
    wait_under_way(&h, &work_of(&h, CLIP_NAME, link.id), None).await;
    h.engine.reset(links(&[&link])).await;
    h.engine.start().await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    let calls = log_lines(&log);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[1]["resumed_from"].is_null(), "{:?}", calls[1]);
    assert_eq!(file_len(&h.target(CLIP_NAME)), 400_000);
}

#[tokio::test]
async fn the_speed_limit_is_passed_and_shared() {
    let mut h = tool_harness(Answer::Normal).await;
    h.settings(|s| {
        s.general.speed_limit_enabled = true;
        s.general.speed_limit_bps = Some(300_000);
        s.general.max_downloads = 3;
    })
    .await;
    let log = h.data.path().join("calls.log");
    let link = add_tool(&h, "clip", &format!("{SLOW}&{}", log_param(&log))).await;
    h.engine.start().await;
    until_polled(&h.engine, "a start with a third of the limit", |_| {
        log_lines(&log).iter().any(|c| passed_rate(c, "100000"))
    })
    .await;
    h.settings(|s| s.general.speed_limit_bps = Some(600_000)).await;
    until_polled(&h.engine, "a new start with the new share", |_| {
        log_lines(&log).last().is_some_and(|c| passed_rate(c, "200000"))
    })
    .await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    assert_eq!(file_len(&h.target(CLIP_NAME)), 400_000);
}

#[tokio::test]
async fn a_job_outside_its_work_folder_is_refused() {
    let mut h = tool_harness(Answer::OutsideItsFolder).await;
    let log = h.data.path().join("calls.log");
    let link = add_tool(&h, "clip", &format!("size=1000&{}", log_param(&log))).await;
    h.engine.start().await;
    h.until("failed", |s| is_state(s, link.id, |st| matches!(st, LinkState::Failed { .. })))
        .await;
    assert!(!log.exists(), "the tool was started");
    assert!(!h.target(CLIP_NAME).exists());
}

#[tokio::test]
async fn the_produced_extension_renames_the_link() {
    let mut h = tool_harness(Answer::AudioOnly).await;
    let link = add_tool(&h, "clip", "size=5000").await;
    h.engine.start().await;
    let snap =
        h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    assert_eq!(link_in(&snap, link.id).name, "Clip.m4a");
    assert_eq!(file_len(&h.target("Clip.m4a")), 5000);
    assert!(!h.target(CLIP_NAME).exists());
}

#[tokio::test]
async fn moving_a_package_removes_the_old_work_folder() {
    let mut h = tool_harness(Answer::Normal).await;
    let log = h.data.path().join("calls.log");
    let (package, added) = h.add("clip", &[tool_link(&format!("{SLOW}&{}", log_param(&log)))]).await;
    let link = &added[0];
    let old_work = work_of(&h, CLIP_NAME, link.id);
    h.engine.start().await;
    wait_under_way(&h, &old_work, None).await;
    h.engine.stop().await;
    assert!(old_work.exists(), "a stop keeps the work folder");
    let moved = h.downloads.join("moved");
    h.engine
        .update_package(PackagePatch {
            id: package.id,
            name: None,
            save_to: Some(moved.display().to_string()),
            comment: None,
            archive_password: None,
            auto_extract: None,
        })
        .await;
    assert!(!old_work.exists(), "the old work folder was left behind");
    h.engine.start().await;
    h.until("finished", |s| is_state(s, link.id, |st| *st == LinkState::Finished)).await;
    assert_eq!(file_len(&moved.join(CLIP_NAME)), 400_000);
    assert!(!tool_work_dir(&moved.join(CLIP_NAME), link.id).exists());
    assert!(!h.target(CLIP_NAME).exists());
    let calls = log_lines(&log);
    assert!(calls.last().unwrap()["resumed_from"].is_null(), "{calls:?}");
}

#[tokio::test]
async fn a_part_link_without_a_plugin_fails_with_the_switch_off_reason() {
    // Added while a plugin took part links; opened again with plain HTTP alone, as after
    // video sites were switched off.
    let h = tool_harness(Answer::Normal).await;
    let part_link = "http://127.0.0.1:9/w#ferrofetch-part=video".to_string();
    let (_, added) = h.add("part", &[part_link]).await;
    let link = &added[0];
    h.engine.shutdown().await;
    let engine = h.reopen().await;
    let mut rx = engine.subscribe();
    engine.force_start(links(&[link])).await;
    let snap = until_on(&engine, &mut rx, "failed", |s| {
        is_state(s, link.id, |st| matches!(st, LinkState::Failed { .. }))
    })
    .await;
    let LinkState::Failed { reason } = state_of(&snap, link.id) else { unreachable!() };
    assert!(reason.contains("Video sites are switched off"), "{reason}");
    engine.shutdown().await;
}

/// Starts an audio-only tool link whose run is held once its file is out, runs `change`
/// (a command that stops the run to move its files) and lets the run report only after
/// the change has stopped it: the tool's rename and the move land together.
async fn change_as_the_tool_finishes<F: std::future::Future<Output = ()>>(
    h: &Harness,
    link: LinkId,
    change: F,
) {
    let gate = fault::hold_tool_finish(&h.target(CLIP_NAME));
    h.engine.start().await;
    until_polled(&h.engine, "the tool's file out", |_| h.target("Clip.m4a").exists()).await;
    let release = async {
        until_polled(&h.engine, "the run stopped for the change", |s| {
            state_of(s, link) == LinkState::Queued
        })
        .await;
        gate.release();
    };
    tokio::join!(change, release);
}

#[tokio::test]
async fn a_folder_change_landing_as_the_tool_finishes_moves_the_produced_file() {
    let h = tool_harness(Answer::AudioOnly).await;
    let (package, added) = h.add("clip", &[tool_link("size=5000")]).await;
    let id = added[0].id;
    let moved = h.downloads.join("moved");
    let patch = PackagePatch {
        id: package.id,
        name: None,
        save_to: Some(moved.display().to_string()),
        comment: None,
        archive_password: None,
        auto_extract: None,
    };
    change_as_the_tool_finishes(&h, id, h.engine.update_package(patch)).await;
    let snap = h.engine.snapshot().await;
    let link = link_in(&snap, id);
    assert_eq!((link.name.as_str(), &link.state), ("Clip.m4a", &LinkState::Finished));
    assert_eq!(file_len(&moved.join("Clip.m4a")), 5000);
    assert!(!h.target("Clip.m4a").exists(), "the file stayed in the old folder");
}

#[tokio::test]
async fn a_rename_landing_as_the_tool_finishes_keeps_the_produced_extension() {
    let h = tool_harness(Answer::AudioOnly).await;
    let id = add_tool(&h, "clip", "size=5000").await.id;
    let patch = LinkPatch { id, name: Some("New.mp4".into()), comment: None };
    change_as_the_tool_finishes(&h, id, h.engine.update_link(patch)).await;
    let snap = h.engine.snapshot().await;
    let link = link_in(&snap, id);
    assert_eq!((link.name.as_str(), &link.state), ("New.m4a", &LinkState::Finished));
    assert_eq!(file_len(&h.target("New.m4a")), 5000);
    assert!(!h.target("Clip.m4a").exists(), "the file kept its old name");
    assert!(!h.target("New.mp4").exists());
}
