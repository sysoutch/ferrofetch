//! The queue end to end: the `Engine` handle against the local test server, with a temp
//! data folder and in-memory secrets. Every wait is on events or observable state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::storage::MemorySecrets;
use ferrofetch_shared::{
    AddLinksRequest, EngineEvent, LinkId, LinkInfo, LinkState, Notice, PackageId, PackageInfo,
    Priority, RunState, Selection, Settings, Snapshot,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tempfile::TempDir;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

/// Longest any single wait may take before the test fails.
const WAIT: Duration = Duration::from_secs(10);
/// The engine batches progress every 250 ms; the test allows timer jitter below that.
const MIN_PROGRESS_GAP: Duration = Duration::from_millis(200);

/// Next event matching `f`, skipping others; fails after `WAIT`.
async fn wait_for(
    rx: &mut Receiver<EngineEvent>,
    mut f: impl FnMut(&EngineEvent) -> bool,
) -> EngineEvent {
    let found = tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(e) if f(&e) => return e,
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => panic!("event stream closed"),
            }
        }
    })
    .await;
    found.expect("timed out waiting for an event")
}

struct Harness {
    engine: Engine,
    rx: Receiver<EngineEvent>,
    server: TestServer,
    secrets: Arc<MemorySecrets>,
    data: TempDir,
    downloads: PathBuf,
}

fn config(data: &Path, downloads: &Path, secrets: Arc<MemorySecrets>) -> EngineConfig {
    EngineConfig {
        data_dir: data.to_path_buf(),
        default_download_dir: downloads.to_path_buf(),
        secrets,
        retry_scale_ms: Some(10),
    }
}

/// A fresh engine with single-connection transfers, so the server's parallel count
/// equals the number of links downloading at once.
async fn harness() -> Harness {
    let data = TempDir::new().unwrap();
    let downloads = data.path().join("downloads");
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(&data.path().join("engine"), &downloads, secrets.clone()))
        .await
        .unwrap();
    let rx = engine.subscribe();
    let h = Harness { engine, rx, server: TestServer::start().await, secrets, data, downloads };
    h.settings(|s| s.general.max_chunks = 1).await;
    h
}

impl Harness {
    async fn settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.engine.snapshot().await.settings;
        f(&mut s);
        self.engine.update_settings(s).await;
    }

    fn file(&self, path: &str, len: usize, seed: u8, bps: Option<u64>) -> String {
        let b = Behaviour { throttle_bps: bps, ..Behaviour::default() };
        self.server.add_file(path, pattern_bytes(len, seed), b)
    }

    /// Adds the URLs as one package and returns it with its links in list order.
    async fn add(&self, package: &str, urls: &[String]) -> (PackageInfo, Vec<LinkInfo>) {
        self.engine
            .add_links(AddLinksRequest {
                text: urls.join("\n"),
                save_to: None,
                package_name: Some(package.to_string()),
                archive_password: None,
                priority: Priority::Default,
                auto_extract: None,
                auto_start: false,
            })
            .await
            .unwrap();
        let snap = self.engine.snapshot().await;
        let p = snap.packages.iter().rev().find(|p| p.name == package).unwrap().clone();
        let links = p.links.iter().map(|id| link_in(&snap, *id).clone()).collect();
        (p, links)
    }

    /// Returns the first snapshot for which `f` holds, re-checking after every event.
    async fn until(&mut self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let snap = self.engine.snapshot().await;
            if f(&snap) {
                return snap;
            }
            match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => {}
                Ok(Err(RecvError::Closed)) => panic!("event stream closed waiting for {what}"),
                Err(_) => panic!("timed out waiting for {what}; states: {:?}", states(&snap)),
            }
        }
    }

    fn target(&self, name: &str) -> PathBuf {
        self.downloads.join(name)
    }
}

fn link_in(snap: &Snapshot, id: LinkId) -> &LinkInfo {
    snap.links.iter().find(|l| l.id == id).expect("link in snapshot")
}

fn state_of(snap: &Snapshot, id: LinkId) -> LinkState {
    link_in(snap, id).state.clone()
}

fn states(snap: &Snapshot) -> Vec<(String, LinkState)> {
    snap.links.iter().map(|l| (l.name.clone(), l.state.clone())).collect()
}

fn all_finished(snap: &Snapshot) -> bool {
    !snap.links.is_empty() && snap.links.iter().all(|l| l.state == LinkState::Finished)
}

fn count_in(snap: &Snapshot, state: &LinkState) -> usize {
    snap.links.iter().filter(|l| &l.state == state).count()
}

fn links(ids: &[&LinkInfo]) -> Selection {
    Selection { packages: vec![], links: ids.iter().map(|l| l.id).collect() }
}

fn part(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", target.display()))
}

fn part_state(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part.state", target.display()))
}

fn urls(h: &Harness, names: &[&str], len: usize, bps: Option<u64>) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| h.file(&format!("/{n}"), len, i as u8 + 1, bps))
        .collect()
}

/// Folds `LinksUpserted` into a per-link state map, for tests that judge each event
/// against the state the stream itself described at that moment.
fn track(states: &mut HashMap<LinkId, LinkState>, event: &EngineEvent) {
    if let EngineEvent::LinksUpserted(links) = event {
        for l in links {
            states.insert(l.id, l.state.clone());
        }
    }
}

// ---------------------------------------------------------------- scheduler and limits

#[tokio::test]
async fn respects_max_downloads() {
    let mut h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 2;
        s.general.max_per_host = 6;
    })
    .await;
    let names = ["a.bin", "b.bin", "c.bin", "d.bin", "e.bin", "f.bin"];
    let list = urls(&h, &names, 30_000, Some(60_000));
    h.add("six", &list).await;
    h.engine.start().await;
    h.until("all six finished", all_finished).await;
    assert_eq!(h.server.max_parallel_total(), 2);
    for (i, n) in names.iter().enumerate() {
        assert_eq!(std::fs::read(h.target(n)).unwrap(), pattern_bytes(30_000, i as u8 + 1));
    }
}

#[tokio::test]
async fn respects_max_per_host() {
    let mut h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 4;
        s.general.max_per_host = 1;
    })
    .await;
    let list = urls(&h, &["a.bin", "b.bin", "c.bin", "d.bin"], 20_000, Some(60_000));
    h.add("one host", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut seen = HashMap::new();
    let mut most_downloading = 0;
    wait_for(&mut rx, |e| {
        track(&mut seen, e);
        let now = seen.values().filter(|s| **s == LinkState::Downloading).count();
        most_downloading = most_downloading.max(now);
        matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))
    })
    .await;
    assert_eq!(most_downloading, 1);
    assert_eq!(h.server.max_parallel_total(), 1);
    assert!(all_finished(&h.engine.snapshot().await));
}

#[tokio::test]
async fn order_and_priority() {
    let h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    let first = urls(&h, &["A.bin", "B.bin", "C.bin"], 5_000, None);
    let (_, abc) = h.add("first", &first).await;
    let second = vec![h.file("/D.bin", 5_000, 9, None)];
    let (p2, _) = h.add("second", &second).await;
    // C's own priority beats everything; D inherits its package's, which beats A and B.
    h.engine.set_priority(links(&[&abc[2]]), Priority::Highest).await;
    let p2_only = Selection { packages: vec![p2.id], links: vec![] };
    h.engine.set_priority(p2_only, Priority::Higher).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut order = Vec::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::LinksUpserted(ls) = e {
            for l in ls.iter().filter(|l| l.state == LinkState::Finished) {
                if !order.contains(&l.name) {
                    order.push(l.name.clone());
                }
            }
        }
        order.len() == 4
    })
    .await;
    assert_eq!(order, ["C.bin", "D.bin", "A.bin", "B.bin"]);
}

#[tokio::test]
async fn disabled_links_are_skipped_by_scheduler() {
    let mut h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin", "c.bin"], 5_000, None);
    let (_, l) = h.add("p", &list).await;
    h.engine.set_enabled(links(&[&l[1]]), false).await;
    h.engine.start().await;
    let snap = h.until("engine stopped", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Finished);
    assert_eq!(state_of(&snap, l[1].id), LinkState::Queued);
    assert_eq!(state_of(&snap, l[2].id), LinkState::Finished);
    assert!(!link_in(&snap, l[1].id).enabled);
    assert_eq!(h.server.hits("/b.bin"), 0);
    assert!(!h.target("b.bin").exists());
}

#[tokio::test]
async fn force_start_ignores_limits() {
    let mut h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 1;
        s.general.max_per_host = 1;
    })
    .await;
    let list = urls(&h, &["a.bin", "b.bin", "c.bin"], 60_000, Some(30_000));
    let (_, l) = h.add("p", &list).await;
    h.engine.start().await;
    h.until("one downloading", |s| count_in(s, &LinkState::Downloading) == 1).await;
    h.engine.force_start(links(&[&l[1], &l[2]])).await;
    h.until("three downloading", |s| count_in(s, &LinkState::Downloading) == 3).await;
    h.until("all finished", all_finished).await;
    assert_eq!(h.server.max_parallel_total(), 3);
}

#[tokio::test]
async fn stop_after_current_lets_running_finish_only() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    let list = urls(&h, &["a.bin", "b.bin", "c.bin"], 30_000, Some(40_000));
    h.add("p", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    h.until("one downloading", |s| count_in(s, &LinkState::Downloading) == 1).await;
    h.engine.stop_after_current(true).await;
    wait_for(&mut rx, |e| *e == EngineEvent::RunStateChanged(RunState::StoppingAfterCurrent)).await;
    wait_for(&mut rx, |e| *e == EngineEvent::RunStateChanged(RunState::Stopped)).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.run_state, RunState::Stopped);
    assert_eq!(count_in(&snap, &LinkState::Finished), 1);
    assert_eq!(count_in(&snap, &LinkState::Queued), 2);
    assert_eq!(h.server.hits("/b.bin") + h.server.hits("/c.bin"), 0);
}

#[tokio::test]
async fn stop_then_start_resumes() {
    let mut h = harness().await;
    const LEN: usize = 600_000;
    let url = h.file("/r.bin", LEN, 5, Some(300_000));
    let (_, l) = h.add("p", &[url]).await;
    h.engine.start().await;
    h.until("a third loaded", |s| link_in(s, l[0].id).bytes_loaded >= LEN as u64 / 3).await;
    h.engine.stop().await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.run_state, RunState::Stopped);
    assert_eq!(state_of(&snap, l[0].id), LinkState::Queued);
    assert!(part(&h.target("r.bin")).exists(), "stop keeps the .part");
    let served_before = h.server.bytes_served("/r.bin");

    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("r.bin")).unwrap(), pattern_bytes(LEN, 5));
    let second_run = h.server.bytes_served("/r.bin") - served_before;
    assert!(second_run < LEN as u64, "second run fetched {second_run} of {LEN} bytes");
}

#[tokio::test]
async fn progress_is_batched() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    let list = urls(&h, &["a.bin", "b.bin"], 60_000, Some(50_000));
    let (_, l) = h.add("p", &list).await;
    let mut seen: HashMap<LinkId, LinkState> =
        l.iter().map(|l| (l.id, l.state.clone())).collect();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut times = Vec::new();
    let mut bad_ticks = Vec::new();
    wait_for(&mut rx, |e| {
        track(&mut seen, e);
        if let EngineEvent::Progress(ticks) = e {
            times.push(Instant::now());
            for t in ticks {
                if seen.get(&t.id) != Some(&LinkState::Downloading) {
                    bad_ticks.push((t.id, seen.get(&t.id).cloned()));
                }
            }
        }
        matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))
    })
    .await;
    assert!(bad_ticks.is_empty(), "ticks for links not downloading: {bad_ticks:?}");
    assert!(times.len() >= 4, "only {} progress events", times.len());
    for pair in times.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(gap >= MIN_PROGRESS_GAP, "progress events {gap:?} apart");
    }
    assert!(all_finished(&h.engine.snapshot().await));
}

#[tokio::test]
async fn all_finished_emits_notices() {
    let h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin"], 5_000, None);
    h.add("pk", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut events = Vec::new();
    wait_for(&mut rx, |e| {
        events.push(e.clone());
        *e == EngineEvent::RunStateChanged(RunState::Stopped)
    })
    .await;
    let at = |want: &EngineEvent| events.iter().position(|e| e == want);
    let finished = at(&EngineEvent::Notice(Notice::PackageFinished { name: "pk".into() }));
    let all = at(&EngineEvent::Notice(Notice::AllFinished));
    let stopped = at(&EngineEvent::RunStateChanged(RunState::Stopped));
    assert!(finished.is_some() && all.is_some() && stopped.is_some(), "{events:?}");
    assert!(finished < all && all < stopped, "{events:?}");
    let package_notices = events.iter().filter(|e| matches!(e, EngineEvent::Notice(_))).count();
    assert_eq!(package_notices, 2, "{events:?}");
}

#[allow(dead_code)]
fn unused(_: PackageId) {}
