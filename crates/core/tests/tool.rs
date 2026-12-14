//! Running an external program as a transfer, against the fake tool (`ferrofetch-faketool`).
//! Nothing here reaches the internet: the fake tool only looks at its arguments and URL.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrofetch_core::transfer::tool::{run_tool, tool_work_dir, ToolCommand, PROGRESS_TEMPLATE};
use ferrofetch_core::{ProgressSink, TransferError};
use ferrofetch_shared::LinkId;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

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
