//! The queue end to end: the `Engine` handle against the local test server, with a temp
//! data folder and in-memory secrets. Every wait is on events or observable state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::{ChangeSet, MemorySecrets, SecretStore, Store};
use ferrofetch_core::{fault, TransferState};
use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, ExtractState, FileExistsPolicy, LinkId, LinkInfo,
    LinkPatch, LinkState, ListKind, MoveTarget, Notice, PackageId, PackageInfo, PackagePatch,
    Priority, PromptAnswer, PromptKind, ProxyEntry, ProxyKind, RemoveMode, RunState, Selection,
    Settings, Snapshot, UserPrompt, LoginHost, SETTINGS_CHANGED_MEANWHILE,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tempfile::TempDir;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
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
        registry: Arc::new(Registry::with_builtin()),
    }
}

/// A fresh engine with single-connection transfers, so the server's parallel count
/// equals the number of links downloading at once.
async fn harness() -> Harness {
    harness_with(TEST_RETRY_MS).await
}

/// Retry waits start at this many milliseconds in tests.
const TEST_RETRY_MS: u64 = 10;

async fn harness_with(retry_ms: u64) -> Harness {
    harness_full(retry_ms, Registry::with_builtin()).await
}

async fn harness_full(retry_ms: u64, registry: Registry) -> Harness {
    let data = TempDir::new().unwrap();
    let downloads = data.path().join("downloads");
    let secrets = Arc::new(MemorySecrets::default());
    let mut cfg = config(&data.path().join("engine"), &downloads, secrets.clone());
    cfg.retry_scale_ms = Some(retry_ms);
    cfg.registry = Arc::new(registry);
    let engine = Engine::open(cfg).await.unwrap();
    let rx = engine.subscribe();
    let h = Harness { engine, rx, server: TestServer::start().await, secrets, data, downloads };
    h.settings(|s| s.general.max_chunks = 1).await;
    h
}

impl Harness {
    async fn settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.engine.snapshot().await.settings;
        f(&mut s);
        self.engine.update_settings(s).await.unwrap();
    }

    fn file(&self, path: &str, len: usize, seed: u8, bps: Option<u64>) -> String {
        let b = Behaviour { throttle_bps: bps, ..Behaviour::default() };
        self.server.add_file(path, pattern_bytes(len, seed), b)
    }

    /// Adds the URLs as one package and returns it with its links in list order.
    async fn add(&self, package: &str, urls: &[String]) -> (PackageInfo, Vec<LinkInfo>) {
        add_direct(
            self,
            AddLinksRequest {
                text: urls.join("\n"),
                save_to: None,
                package_name: Some(package.to_string()),
                archive_password: None,
                priority: Priority::Default,
                auto_extract: None,
                auto_start: false,
            },
        )
        .await;
        let snap = self.engine.snapshot().await;
        let p = snap.packages.iter().rev().find(|p| p.name == package).unwrap().clone();
        let links = p.links.iter().map(|id| link_in(&snap, *id).clone()).collect();
        (p, links)
    }

    /// Returns the first snapshot for which `f` holds, re-checking after every event.
    async fn until(&mut self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
        until_on(&self.engine, &mut self.rx, what, f).await
    }

    fn target(&self, name: &str) -> PathBuf {
        self.downloads.join(name)
    }
}

/// Puts the links of `req` (one URL per line) straight into the Downloads list, as these
/// tests need them: with `auto_add` on, the grabber moves each link there as soon as its
/// check is done. Returns once every one of them is in Downloads.
async fn add_direct(h: &Harness, req: AddLinksRequest) {
    if !h.engine.snapshot().await.settings.grabber.auto_add {
        h.settings(|s| s.grabber.auto_add = true).await;
    }
    let wanted: Vec<String> =
        req.text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let mut rx = h.engine.subscribe();
    h.engine.add_links(req).await.unwrap();
    until_on(&h.engine, &mut rx, "the added links in Downloads", |s| {
        wanted.iter().all(|url| {
            s.links.iter().any(|l| {
                &l.url == url
                    && s.packages.iter().any(|p| p.id == l.package_id && p.list == ListKind::Downloads)
            })
        })
    })
    .await;
}

async fn until_on(
    engine: &Engine,
    rx: &mut Receiver<EngineEvent>,
    what: &str,
    f: impl Fn(&Snapshot) -> bool,
) -> Snapshot {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let snap = engine.snapshot().await;
        if f(&snap) {
            return snap;
        }
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => {}
            Ok(Err(RecvError::Closed)) => panic!("event stream closed waiting for {what}"),
            Err(_) => panic!("timed out waiting for {what}; states: {:?}", states(&snap)),
        }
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
    let h = harness().await;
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
    let h = harness().await;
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


// ---------------------------------------------------------------- list actions

fn pkgs(ids: &[&PackageInfo]) -> Selection {
    Selection { packages: ids.iter().map(|p| p.id).collect(), links: vec![] }
}

fn download_order(snap: &Snapshot) -> Vec<String> {
    snap.packages
        .iter()
        .filter(|p| p.list == ListKind::Downloads)
        .map(|p| p.name.clone())
        .collect()
}

fn link_names(snap: &Snapshot, package: PackageId) -> Vec<String> {
    let p = snap.packages.iter().find(|p| p.id == package).expect("package in snapshot");
    p.links.iter().map(|id| link_in(snap, *id).name.clone()).collect()
}

fn package_named<'a>(snap: &'a Snapshot, name: &str) -> &'a PackageInfo {
    snap.packages.iter().find(|p| p.name == name).expect("package by name")
}

/// The next `Reordered` event's package names.
async fn next_reorder(h: &mut Harness) -> Vec<String> {
    let event = wait_for(&mut h.rx, |e| matches!(e, EngineEvent::Reordered { .. })).await;
    let EngineEvent::Reordered { list, packages } = event else { unreachable!() };
    assert_eq!(list, ListKind::Downloads);
    let snap = h.engine.snapshot().await;
    let names: Vec<String> = packages
        .iter()
        .map(|id| snap.packages.iter().find(|p| p.id == *id).unwrap().name.clone())
        .collect();
    assert_eq!(names, download_order(&snap), "the event and the snapshot agree");
    names
}

/// The next `PackagesUpserted` that carries `package`, as its link names.
async fn next_package_update(h: &mut Harness, package: PackageId) -> Vec<String> {
    let event = wait_for(&mut h.rx, |e| {
        matches!(e, EngineEvent::PackagesUpserted(ps) if ps.iter().any(|p| p.id == package))
    })
    .await;
    let EngineEvent::PackagesUpserted(ps) = event else { unreachable!() };
    let p = ps.into_iter().find(|p| p.id == package).unwrap();
    let snap = h.engine.snapshot().await;
    let names: Vec<String> = p.links.iter().map(|id| link_in(&snap, *id).name.clone()).collect();
    assert_eq!(names, link_names(&snap, package), "the event and the snapshot agree");
    names
}

#[tokio::test]
async fn move_items_top_bottom_up_down_and_into_package() {
    let mut h = harness().await;
    let (p1, _) = h.add("P1", &[h.file("/1.bin", 10, 1, None)]).await;
    let (p2, _) = h.add("P2", &[h.file("/2.bin", 10, 2, None)]).await;
    let (p3, _) = h.add("P3", &[h.file("/3.bin", 10, 3, None)]).await;
    let (p4, _) = h.add("P4", &[h.file("/4.bin", 10, 4, None)]).await;
    h.rx = h.engine.subscribe();

    h.engine.move_items(pkgs(&[&p3]), MoveTarget::Top).await;
    assert_eq!(next_reorder(&mut h).await, ["P3", "P1", "P2", "P4"]);
    h.engine.move_items(pkgs(&[&p1]), MoveTarget::Bottom).await;
    assert_eq!(next_reorder(&mut h).await, ["P3", "P2", "P4", "P1"]);
    // A block moves together and keeps its order.
    h.engine.move_items(pkgs(&[&p4, &p2]), MoveTarget::Up).await;
    assert_eq!(next_reorder(&mut h).await, ["P2", "P4", "P3", "P1"]);
    h.engine.move_items(pkgs(&[&p2]), MoveTarget::Down).await;
    assert_eq!(next_reorder(&mut h).await, ["P4", "P2", "P3", "P1"]);
    h.engine.move_items(pkgs(&[&p4, &p3]), MoveTarget::Before(p1.id)).await;
    assert_eq!(next_reorder(&mut h).await, ["P2", "P4", "P3", "P1"]);
    h.engine.move_items(pkgs(&[&p2, &p3]), MoveTarget::Before(p1.id)).await;
    assert_eq!(next_reorder(&mut h).await, ["P4", "P2", "P3", "P1"]);

    // Links inside one package.
    let names = ["a", "b", "c", "d"];
    let list: Vec<String> = names.iter().map(|n| h.file(&format!("/{n}"), 10, 5, None)).collect();
    let (p, l) = h.add("letters", &list).await;
    h.rx = h.engine.subscribe();
    h.engine.move_items(links(&[&l[2]]), MoveTarget::Top).await;
    assert_eq!(next_package_update(&mut h, p.id).await, ["c", "a", "b", "d"]);
    h.engine.move_items(links(&[&l[0]]), MoveTarget::Bottom).await;
    assert_eq!(next_package_update(&mut h, p.id).await, ["c", "b", "d", "a"]);
    h.engine.move_items(links(&[&l[3], &l[1]]), MoveTarget::Up).await;
    assert_eq!(next_package_update(&mut h, p.id).await, ["b", "d", "c", "a"]);
    h.engine.move_items(links(&[&l[1]]), MoveTarget::Down).await;
    assert_eq!(next_package_update(&mut h, p.id).await, ["d", "b", "c", "a"]);

    // Into another package at an index; the moved links keep their relative order.
    let others: Vec<String> = ["x", "y"].iter().map(|n| h.file(&format!("/{n}"), 10, 6, None)).collect();
    let (q, _) = h.add("others", &others).await;
    h.rx = h.engine.subscribe();
    h.engine
        .move_items(links(&[&l[2], &l[1]]), MoveTarget::IntoPackage { package: q.id, index: 1 })
        .await;
    let moved = wait_for(&mut h.rx, |e| {
        matches!(e, EngineEvent::LinksUpserted(ls) if ls.iter().any(|x| x.id == l[1].id))
    })
    .await;
    let EngineEvent::LinksUpserted(moved) = moved else { unreachable!() };
    let mut moved: Vec<(String, PackageId)> = moved.iter().map(|l| (l.name.clone(), l.package_id)).collect();
    moved.sort();
    assert_eq!(moved, [("b".to_string(), q.id), ("c".to_string(), q.id)]);
    let snap = h.engine.snapshot().await;
    assert_eq!(link_names(&snap, q.id), ["x", "b", "c", "y"]);
    assert_eq!(link_names(&snap, p.id), ["d", "a"]);

    // Moving the last links out removes the emptied package.
    h.engine
        .move_items(links(&[&l[3], &l[0]]), MoveTarget::IntoPackage { package: q.id, index: 99 })
        .await;
    let removed = wait_for(&mut h.rx, |e| matches!(e, EngineEvent::Removed { .. })).await;
    assert_eq!(removed, EngineEvent::Removed { packages: vec![p.id], links: vec![] });
    let snap = h.engine.snapshot().await;
    assert_eq!(link_names(&snap, q.id), ["x", "b", "c", "y", "d", "a"]);
    assert!(snap.packages.iter().all(|x| x.id != p.id));
}

#[tokio::test]
async fn sort_list_reorders_packages_and_links() {
    let mut h = harness().await;
    let (_, l) = h
        .add("beta", &[h.file("/big.bin", 300, 1, None), h.file("/small.bin", 100, 2, None)])
        .await;
    // Served without a length or ranges and refusing HEAD, so its check cannot learn
    // the size either (an empty HEAD answer would carry a length of 0).
    let chunked = Behaviour { content_length: false, ranges: false, head_allowed: false, ..Behaviour::default() };
    let unknown = h.server.add_file("/unknown.bin", pattern_bytes(200, 3), chunked);
    h.add("alpha", &[h.file("/z.bin", 50, 4, None), h.file("/m.bin", 60, 5, None)]).await;
    h.add("gamma", &[unknown]).await;
    // Sizes become known by downloading; "unknown.bin" is disabled and stays unknown.
    let snap = h.engine.snapshot().await;
    let gamma_link = package_named(&snap, "gamma").links[0];
    let off = Selection { packages: vec![], links: vec![gamma_link] };
    h.engine.set_enabled(off, false).await;
    h.engine.start().await;
    h.until("stopped", |s| s.run_state == RunState::Stopped).await;

    h.engine.sort_list(ListKind::Downloads, "name".into(), true).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["alpha", "beta", "gamma"]);
    assert_eq!(link_names(&snap, package_named(&snap, "alpha").id), ["m.bin", "z.bin"]);
    assert_eq!(link_names(&snap, l[0].package_id), ["big.bin", "small.bin"]);

    h.engine.sort_list(ListKind::Downloads, "name".into(), false).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["gamma", "beta", "alpha"]);
    assert_eq!(link_names(&snap, l[0].package_id), ["small.bin", "big.bin"]);

    // Package size is the sum of its links; an unknown size sorts last when ascending.
    h.engine.sort_list(ListKind::Downloads, "size".into(), true).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["alpha", "beta", "gamma"]);
    assert_eq!(link_names(&snap, l[0].package_id), ["small.bin", "big.bin"]);

    // An unknown column changes nothing, and the order survives a restart.
    h.engine.sort_list(ListKind::Downloads, "colour".into(), true).await;
    let before = h.engine.snapshot().await;
    assert_eq!(download_order(&before), ["alpha", "beta", "gamma"]);
    h.engine.shutdown().await;
    let engine = Engine::open(config(&h.data.path().join("engine"), &h.downloads, h.secrets.clone()))
        .await
        .unwrap();
    let after = engine.snapshot().await;
    assert_eq!(after.packages, before.packages);
    engine.shutdown().await;
}

/// The merged package is never nameless: without a new name it keeps the name of the
/// first package (in list order), as the page's "Merge into new package" relies on.
#[tokio::test]
async fn a_merge_without_a_name_keeps_the_first_packages_name() {
    let h = harness().await;
    let (p1, _) = h.add("check-a", &[h.file("/a", 10, 1, None)]).await;
    let (p2, _) = h.add("check-b", &[h.file("/b", 10, 2, None)]).await;
    let mut rx = h.engine.subscribe();
    h.engine.merge_packages(pkgs(&[&p2, &p1]), "  ".into()).await;
    wait_for(&mut rx, |e| matches!(e, EngineEvent::Removed { .. })).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["check-a"]);
    assert_eq!(link_names(&snap, p1.id), ["a", "b"]);
}

#[tokio::test]
async fn merge_and_split_packages() {
    let h = harness().await;
    let (p1, l1) = h.add("one", &[h.file("/a", 10, 1, None), h.file("/b", 10, 2, None)]).await;
    let (p2, _) = h.add("two", &[h.file("/c", 10, 3, None)]).await;
    let (p3, _) = h.add("three", &[h.file("/d", 10, 4, None)]).await;
    h.engine
        .update_package(PackagePatch {
            id: p1.id,
            name: None,
            save_to: Some(h.downloads.join("sub").display().to_string()),
            comment: Some("note".into()),
            archive_password: Some(Some("pw".into())),
            auto_extract: Some(false),
        })
        .await;
    h.engine.set_priority(pkgs(&[&p1]), Priority::Higher).await;

    // Selected out of list order: the first in list order (p1) receives the links.
    let mut rx = h.engine.subscribe();
    h.engine.merge_packages(pkgs(&[&p3, &p1]), "merged".into()).await;
    let removed = wait_for(&mut rx, |e| matches!(e, EngineEvent::Removed { .. })).await;
    assert_eq!(removed, EngineEvent::Removed { packages: vec![p3.id], links: vec![] });
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["merged", "two"]);
    assert_eq!(link_names(&snap, p1.id), ["a", "b", "d"]);
    assert!(snap.links.iter().filter(|l| l.name == "d").all(|l| l.package_id == p1.id));

    // Split b and d into a new package right after their package, same settings.
    let d = snap.links.iter().find(|l| l.name == "d").unwrap().id;
    h.engine.split_to_new_package(vec![d, l1[1].id], "split".into()).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(download_order(&snap), ["merged", "split", "two"]);
    let split = package_named(&snap, "split");
    let merged = package_named(&snap, "merged");
    assert_eq!(link_names(&snap, split.id), ["b", "d"]);
    assert_eq!(link_names(&snap, merged.id), ["a"]);
    assert_eq!(split.save_to, merged.save_to);
    assert_eq!(split.priority, Priority::Higher);
    assert_eq!(split.archive_password.as_deref(), Some("pw"));
    assert!(snap.links.iter().filter(|l| l.name == "b").all(|l| l.package_id == split.id));
    assert_eq!(merged.comment, "note");
    assert!(!merged.auto_extract);
    let _ = p2;
}

#[tokio::test]
async fn update_link_renames_with_a_safe_name() {
    let h = harness().await;
    let (_, l) = h.add("p", &[h.file("/a.bin", 10, 1, None)]).await;
    h.engine
        .update_link(LinkPatch { id: l[0].id, name: Some("..\\evil:name?.bin".into()), comment: Some("c".into()) })
        .await;
    let snap = h.engine.snapshot().await;
    let link = link_in(&snap, l[0].id);
    assert_eq!(link.name, "evil_name_.bin");
    assert_eq!(link.comment, "c");
}

#[tokio::test]
async fn confirm_moves_grabber_packages_to_downloads() {
    let data = TempDir::new().unwrap();
    let dir = data.path().join("engine");
    // The grabber is filled by a later task; here the lists are written directly.
    {
        let store = Store::open(&dir).unwrap();
        let mut changes = ChangeSet::default();
        for (pos, id) in [(0, 1u64), (1, 2), (2, 3)] {
            let link = stored_link(id, id);
            changes.upsert_links.push(link);
            changes.upsert_packages.push((stored_package(id, ListKind::Grabber, &[id]), pos));
        }
        changes.upsert_links.push(stored_link(4, 4));
        changes.upsert_packages.push((stored_package(4, ListKind::Downloads, &[4]), 0));
        store.save_batch(&changes).unwrap();
    }
    let downloads = data.path().join("dl");
    let engine = Engine::open(config(&dir, &downloads, Arc::new(MemorySecrets::default())))
        .await
        .unwrap();
    let mut rx = engine.subscribe();
    let grab = |snap: &Snapshot, list| -> Vec<u64> {
        snap.packages.iter().filter(|p| p.list == list).map(|p| p.id.0).collect()
    };
    engine.confirm(Selection { packages: vec![PackageId(3), PackageId(1)], links: vec![] }).await.unwrap();
    let snap = engine.snapshot().await;
    assert_eq!(grab(&snap, ListKind::Grabber), [2]);
    assert_eq!(grab(&snap, ListKind::Downloads), [4, 1, 3]);
    let reorders: Vec<EngineEvent> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|e| matches!(e, EngineEvent::Reordered { .. }))
        .collect();
    assert!(reorders.contains(&EngineEvent::Reordered {
        list: ListKind::Downloads,
        packages: vec![PackageId(4), PackageId(1), PackageId(3)]
    }));
    // An empty selection confirms everything left.
    engine.confirm(Selection::default()).await.unwrap();
    let snap = engine.snapshot().await;
    assert!(grab(&snap, ListKind::Grabber).is_empty());
    assert_eq!(grab(&snap, ListKind::Downloads), [4, 1, 3, 2]);
    engine.shutdown().await;
    // Saved: the order is the same after a restart.
    let engine = Engine::open(config(&dir, &downloads, Arc::new(MemorySecrets::default())))
        .await
        .unwrap();
    assert_eq!(grab(&engine.snapshot().await, ListKind::Downloads), [4, 1, 3, 2]);
    engine.shutdown().await;
}

fn stored_link(id: u64, package: u64) -> LinkInfo {
    LinkInfo {
        id: LinkId(id),
        package_id: PackageId(package),
        url: format!("http://127.0.0.1:9/{id}.bin"),
        name: format!("{id}.bin"),
        host: "127.0.0.1".into(),
        size: None,
        state: LinkState::Queued,
        // Checked before it was saved: a Grabber link of unknown availability would be
        // checked again at startup, and cannot be confirmed while that runs.
        availability: Availability::Online,
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: 0,
        finished_at: None,
        comment: String::new(),
        pending_intake: None,
        scan_progress: None,
    }
}

fn stored_package(id: u64, list: ListKind, links: &[u64]) -> PackageInfo {
    PackageInfo {
        id: PackageId(id),
        list,
        name: format!("p{id}"),
        save_to: String::new(),
        comment: String::new(),
        priority: Priority::Default,
        archive_password: None,
        auto_extract: false,
        extract_state: ExtractState::Idle,
        links: links.iter().map(|l| LinkId(*l)).collect(),
        added_at: 0,
        finish_announced: false,
        extracted: Vec::new(),
    }
}

#[tokio::test]
async fn failed_link_has_reason_and_retry_works() {
    let mut h = harness().await;
    // There when checked (so it reaches Downloads), gone when downloaded.
    let missing = h.file("/later.bin", 1_000, 1, None);
    let (_, l) = h.add("pk", &[missing]).await;
    h.server.remove("/later.bin");
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let notice = wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFailed { .. }))).await;
    let snap = h.engine.snapshot().await;
    let LinkState::Failed { reason } = state_of(&snap, l[0].id) else {
        panic!("not failed: {:?}", state_of(&snap, l[0].id))
    };
    assert!(reason.contains("404"), "{reason}");
    assert_eq!(notice, EngineEvent::Notice(Notice::PackageFailed { name: "pk".into(), reason }));
    assert_eq!(h.server.hits("/later.bin"), 0, "a 404 is not retried");
    h.until("stopped", |s| s.run_state == RunState::Stopped).await;

    // The file appears; retry queues the link again and it downloads.
    h.file("/later.bin", 20_000, 7, None);
    h.engine.retry(links(&[&l[0]])).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("later.bin")).unwrap(), pattern_bytes(20_000, 7));

    // Retry leaves links in other states alone.
    h.engine.retry(links(&[&l[0]])).await;
    assert_eq!(state_of(&h.engine.snapshot().await, l[0].id), LinkState::Finished);
}

#[tokio::test]
async fn transient_failures_wait_then_finish() {
    let h = harness().await;
    let b = Behaviour { fail_first: 2, ..Behaviour::default() };
    let url = h.server.add_file("/flaky.bin", pattern_bytes(10_000, 3), b);
    let (_, l) = h.add("p", &[url]).await;
    let mut seen = Vec::new();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    wait_for(&mut rx, |e| {
        if let EngineEvent::LinksUpserted(ls) = e {
            seen.extend(ls.iter().filter(|x| x.id == l[0].id).map(|x| x.state.clone()));
        }
        matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))
    })
    .await;
    let waits = seen.iter().filter(|s| matches!(s, LinkState::Waiting { .. })).count();
    assert_eq!(waits, 2, "{seen:?}");
    assert_eq!(seen.last(), Some(&LinkState::Finished));
    assert_eq!(h.server.hits("/flaky.bin"), 3);
}

#[tokio::test]
async fn reset_deletes_part_and_requeues() {
    let mut h = harness().await;
    const LEN: usize = 400_000;
    let url = h.file("/r.bin", LEN, 4, Some(200_000));
    let (_, l) = h.add("p", &[url]).await;
    let target = h.target("r.bin");
    h.engine.start().await;
    h.until("some bytes", |s| link_in(s, l[0].id).bytes_loaded > 0).await;
    h.engine.stop().await;
    assert!(part(&target).exists());

    h.engine.reset(links(&[&l[0]])).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Queued);
    assert_eq!(link_in(&snap, l[0].id).bytes_loaded, 0);
    assert!(!part(&target).exists());
    assert!(!part_state(&target).exists());

    // It starts over from zero and finishes.
    let served = h.server.bytes_served("/r.bin");
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(&target).unwrap(), pattern_bytes(LEN, 4));
    assert!(h.server.bytes_served("/r.bin") - served >= LEN as u64);

    // Resetting a finished link deletes the file too.
    h.engine.reset(links(&[&l[0]])).await;
    let snap = h.engine.snapshot().await;
    assert!(!target.exists());
    assert_eq!(link_in(&snap, l[0].id).finished_at, None);
    assert_eq!(state_of(&snap, l[0].id), LinkState::Queued);
}

#[tokio::test]
async fn remove_with_files_deletes_part_and_finished_file() {
    let mut h = harness().await;
    let done = h.file("/done.bin", 5_000, 1, None);
    let (_, first) = h.add("first", &[done]).await;
    h.engine.start().await;
    h.until("first finished", all_finished).await;
    let slow = h.file("/slow.bin", 400_000, 2, Some(100_000));
    let (p2, second) = h.add("second", &[slow]).await;
    h.engine.start().await;
    h.until("bytes", |s| link_in(s, second[0].id).bytes_loaded > 0).await;
    let (finished, partial) = (h.target("done.bin"), h.target("slow.bin"));
    assert!(finished.exists() && part(&partial).exists());

    let mut rx = h.engine.subscribe();
    h.engine.remove(links(&[&first[0], &second[0]]), RemoveMode::WithFiles).await;
    assert!(!finished.exists());
    assert!(!part(&partial).exists());
    assert!(!part_state(&partial).exists());
    let snap = h.engine.snapshot().await;
    assert!(snap.links.is_empty() && snap.packages.is_empty(), "{snap:?}");
    let removed = wait_for(&mut rx, |e| matches!(e, EngineEvent::Removed { .. })).await;
    let EngineEvent::Removed { mut packages, mut links } = removed else { unreachable!() };
    packages.sort();
    links.sort();
    assert_eq!(packages, [first[0].package_id, p2.id]);
    assert_eq!(links, [first[0].id, second[0].id]);
    h.until("stopped", |s| s.run_state == RunState::Stopped).await;

    // List only: the file stays.
    let keep = h.file("/keep.bin", 5_000, 3, None);
    let (p3, _) = h.add("third", &[keep]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    h.engine.remove(pkgs(&[&p3]), RemoveMode::ListOnly).await;
    assert!(h.target("keep.bin").exists());
    assert!(h.engine.snapshot().await.packages.is_empty());
}

// ---------------------------------------------------------------- prompts, settings, network

/// A window that loads the snapshot (at start, or after missing events) sees every open
/// question, and none that has been answered.
#[tokio::test]
async fn snapshot_carries_open_prompts_until_they_are_answered() {
    let h = harness().await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    for n in ["a.bin", "b.bin"] {
        std::fs::write(h.target(n), b"already here").unwrap();
    }
    let list = urls(&h, &["a.bin", "b.bin"], 2_000, None);
    h.add("p", &list).await;
    assert!(h.engine.snapshot().await.prompts.is_empty());
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut asked: Vec<UserPrompt> = Vec::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::Prompt(p) = e {
            asked.push(p.clone());
        }
        asked.len() == 2
    })
    .await;
    asked.sort_by_key(|p| p.id);
    assert_eq!(h.engine.snapshot().await.prompts, asked, "open questions, in id order");

    h.engine.answer_prompt(asked[0].id, PromptAnswer::Skip).await;
    wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(asked[0].id)).await;
    assert_eq!(h.engine.snapshot().await.prompts, vec![asked[1].clone()]);

    h.engine.answer_prompt(asked[1].id, PromptAnswer::Cancel).await;
    wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(asked[1].id)).await;
    assert!(h.engine.snapshot().await.prompts.is_empty());
}

#[tokio::test]
async fn file_exists_ask_prompts_and_honours_answer() {
    let mut h = harness().await;
    const LEN: usize = 8_000;
    let old = b"already here".to_vec();
    std::fs::create_dir_all(&h.downloads).unwrap();
    for n in ["a.bin", "b.bin", "c.bin", "d.bin"] {
        std::fs::write(h.target(n), &old).unwrap();
    }
    let list = urls(&h, &["a.bin", "b.bin", "c.bin", "d.bin"], LEN, None);
    let (_, l) = h.add("p", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut prompts: HashMap<String, u64> = HashMap::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::Prompt(UserPrompt { id, kind: PromptKind::FileExists { path } }) = e {
            let name = Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
            prompts.insert(name, *id);
        }
        prompts.len() == 4
    })
    .await;
    let mut ids: Vec<u64> = prompts.values().copied().collect();
    ids.sort();
    assert_eq!(ids, [1, 2, 3, 4], "prompt ids count up from 1");
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.run_state, RunState::Running, "an open question keeps the run going");
    for (i, n) in ["a.bin", "b.bin", "c.bin", "d.bin"].iter().enumerate() {
        assert_eq!(state_of(&snap, l[i].id), LinkState::NeedsInput { prompt_id: prompts[*n] });
    }
    assert_eq!(h.server.hits("/a.bin"), 0, "nothing is fetched before the answer");

    h.engine.answer_prompt(prompts["a.bin"], PromptAnswer::Rename).await;
    h.engine.answer_prompt(prompts["b.bin"], PromptAnswer::Skip).await;
    h.engine.answer_prompt(prompts["c.bin"], PromptAnswer::Overwrite).await;
    // Stopping a link withdraws its question.
    h.engine.stop_items(links(&[&l[3]])).await;
    let mut closed = Vec::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::PromptClosed(id) = e {
            closed.push(*id);
        }
        closed.len() == 4
    })
    .await;
    closed.sort();
    assert_eq!(closed, [1, 2, 3, 4]);

    let snap = h.until("answers applied", |s| s.run_state == RunState::Stopped).await;
    let a = link_in(&snap, l[0].id);
    assert_eq!((a.name.as_str(), &a.state), ("a (2).bin", &LinkState::Finished));
    assert!(matches!(state_of(&snap, l[1].id), LinkState::Skipped { .. }));
    assert_eq!(state_of(&snap, l[2].id), LinkState::Finished);
    assert_eq!(state_of(&snap, l[3].id), LinkState::Stopped);
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), old);
    assert_eq!(std::fs::read(h.target("a (2).bin")).unwrap(), pattern_bytes(LEN, 1));
    assert_eq!(std::fs::read(h.target("b.bin")).unwrap(), old);
    assert_eq!(std::fs::read(h.target("c.bin")).unwrap(), pattern_bytes(LEN, 3));
    assert_eq!(std::fs::read(h.target("d.bin")).unwrap(), old);
    // Answering a closed prompt again does nothing.
    h.engine.answer_prompt(prompts["a.bin"], PromptAnswer::Overwrite).await;
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), old);
}

#[tokio::test]
async fn file_exists_policies_apply_without_asking() {
    let mut h = harness().await;
    let old = b"old".to_vec();
    std::fs::create_dir_all(&h.downloads).unwrap();
    for (policy, name, seed) in [
        (FileExistsPolicy::Skip, "s.bin", 1u8),
        (FileExistsPolicy::Rename, "r.bin", 2),
        (FileExistsPolicy::Overwrite, "o.bin", 3),
    ] {
        std::fs::write(h.target(name), &old).unwrap();
        h.settings(|s| s.general.file_exists = policy).await;
        let url = h.file(&format!("/{name}"), 3_000, seed, None);
        let (_, l) = h.add(name, &[url]).await;
        h.engine.start().await;
        let snap = h.until("settled", |s| s.run_state == RunState::Stopped).await;
        let link = link_in(&snap, l[0].id);
        match policy {
            FileExistsPolicy::Skip => {
                assert!(matches!(link.state, LinkState::Skipped { .. }), "{:?}", link.state);
                assert_eq!(std::fs::read(h.target(name)).unwrap(), old);
            }
            FileExistsPolicy::Rename => {
                assert_eq!(link.name, "r (2).bin");
                assert_eq!(std::fs::read(h.target("r (2).bin")).unwrap(), pattern_bytes(3_000, seed));
                assert_eq!(std::fs::read(h.target(name)).unwrap(), old);
            }
            _ => assert_eq!(std::fs::read(h.target(name)).unwrap(), pattern_bytes(3_000, seed)),
        }
    }
}

#[tokio::test]
async fn settings_change_applies_live() {
    let mut h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 1;
        s.general.max_per_host = 5;
    })
    .await;
    let list = urls(&h, &["a.bin", "b.bin", "c.bin"], 60_000, Some(30_000));
    let (p, _) = h.add("p", &list).await;
    h.engine.start().await;
    h.until("one downloading", |s| count_in(s, &LinkState::Downloading) == 1).await;
    let mut rx = h.engine.subscribe();
    h.settings(|s| s.general.max_downloads = 3).await;
    let changed = wait_for(&mut rx, |e| matches!(e, EngineEvent::SettingsChanged(_))).await;
    assert!(matches!(changed, EngineEvent::SettingsChanged(s) if s.general.max_downloads == 3));
    h.until("three downloading", |s| count_in(s, &LinkState::Downloading) == 3).await;
    h.engine.remove(pkgs(&[&p]), RemoveMode::WithFiles).await;

    // The speed limit reaches transfers: held down while on, gone once switched off.
    const LEN: usize = 400_000;
    const LIMIT: u64 = 20_000;
    const PROBE: u64 = 40_000;
    h.settings(|s| {
        s.general.speed_limit_bps = Some(LIMIT);
        s.general.speed_limit_enabled = true;
    })
    .await;
    let url = h.file("/limited.bin", LEN, 9, None);
    let (_, l) = h.add("limited", &[url]).await;
    let started = Instant::now();
    h.engine.start().await;
    h.until("probe bytes", |s| link_in(s, l[0].id).bytes_loaded >= PROBE).await;
    let elapsed = started.elapsed();
    // The bucket starts empty, so PROBE bytes need PROBE / LIMIT seconds at least.
    assert!(elapsed >= Duration::from_millis(1_500), "limit not applied: {elapsed:?}");
    // At the limit the rest would take 18 s, far past the wait below.
    h.settings(|s| s.general.speed_limit_enabled = false).await;
    h.until("finished unlimited", all_finished).await;
    assert_eq!(std::fs::read(h.target("limited.bin")).unwrap(), pattern_bytes(LEN, 9));
}

#[tokio::test]
async fn stored_login_is_used() {
    let mut h = harness().await;
    let creds = ("user".to_string(), "s3cret-pw".to_string());
    let b = Behaviour { basic_auth: Some(creds.clone()), ..Behaviour::default() };
    let url = h.server.add_file("/private.bin", pattern_bytes(9_000, 6), b);
    let (_, l) = h.add("p", &[url]).await;
    h.engine.start().await;
    let snap = h.until("refused", |s| s.run_state == RunState::Stopped).await;
    assert!(matches!(state_of(&snap, l[0].id), LinkState::Failed { reason } if reason.contains("401")));

    h.engine.set_login("127.0.0.1".into(), creds.0.clone(), creds.1.clone()).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert!(snap.settings.login_hosts.iter().any(|x| x.host == "127.0.0.1" && x.username == "user"));
    let file = std::fs::read_to_string(h.data.path().join("engine").join("settings.json")).unwrap();
    assert!(!file.contains(&creds.1), "the password must not reach the settings file");
    assert!(file.contains("127.0.0.1"));

    h.engine.retry(links(&[&l[0]])).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("private.bin")).unwrap(), pattern_bytes(9_000, 6));

    h.engine.remove_login("127.0.0.1".into()).await.unwrap();
    assert!(h.engine.snapshot().await.settings.login_hosts.is_empty());
    let _ = &h.secrets;
}

// ---------------------------------------------------------------- settings revisions

/// The revision counts every change the engine applies, whoever made it.
#[tokio::test]
async fn the_settings_revision_counts_every_kind_of_change() {
    let data = TempDir::new().unwrap();
    let downloads = data.path().join("downloads");
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(&data.path().join("engine"), &downloads, secrets)).await.unwrap();
    let first = engine.snapshot().await.settings;
    assert_eq!(first.revision, 1, "filling in the download folder at first start is a change");
    let mut rx = engine.subscribe();

    let mut s = first.clone();
    s.general.max_downloads = 7;
    engine.update_settings(s).await.unwrap();
    assert_eq!(engine.snapshot().await.settings.revision, 2);
    engine.set_login("example.test".into(), "u".into(), "p".into()).await.unwrap();
    assert_eq!(engine.snapshot().await.settings.revision, 3);
    engine.remove_login("example.test".into()).await.unwrap();
    let last = engine.snapshot().await.settings;
    assert_eq!(last.revision, 4);
    let mut echoed = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let EngineEvent::SettingsChanged(s) = event {
            echoed.push(s.revision);
        }
    }
    assert_eq!(echoed, [2, 3, 4], "every SettingsChanged carries the new revision");
    // It is saved with the settings, so it goes on counting after a restart.
    let file = std::fs::read_to_string(data.path().join("engine").join("settings.json")).unwrap();
    assert!(file.contains("\"revision\": 4"), "{file}");
    engine.shutdown().await;
}

/// A save built before another change is refused and changes nothing; built again on
/// the newest settings it goes through and both changes are kept.
#[tokio::test]
async fn a_save_based_on_an_older_revision_is_refused() {
    let h = harness().await;
    let stale = h.engine.snapshot().await.settings;
    let mut first = stale.clone();
    first.general.max_downloads = 7;
    h.engine.update_settings(first).await.unwrap();

    let mut late = stale.clone();
    late.general.max_retries = 9;
    let refused = h.engine.update_settings(late).await.unwrap_err();
    assert_eq!(refused.to_string(), SETTINGS_CHANGED_MEANWHILE);
    let now = h.engine.snapshot().await.settings;
    assert_eq!(now.revision, stale.revision + 1, "a refused save changes nothing");
    assert_eq!((now.general.max_downloads, now.general.max_retries), (7, stale.general.max_retries));

    let mut rebased = now.clone();
    rebased.general.max_retries = 9;
    h.engine.update_settings(rebased).await.unwrap();
    let after = h.engine.snapshot().await.settings;
    assert_eq!((after.general.max_downloads, after.general.max_retries), (7, 9));
    assert_eq!(after.revision, stale.revision + 2);
}

/// A login added by `set_login` meanwhile is not lost by a save built before it.
#[tokio::test]
async fn a_login_added_meanwhile_survives_an_older_save() {
    let h = harness().await;
    let mut stale = h.engine.snapshot().await.settings;
    stale.general.max_downloads = 6;
    h.engine.set_login("example.test".into(), "alice".into(), "pw".into()).await.unwrap();
    assert!(h.engine.update_settings(stale).await.is_err(), "built before the login was added");
    let mut rebased = h.engine.snapshot().await.settings;
    rebased.general.max_downloads = 6;
    h.engine.update_settings(rebased).await.unwrap();
    let s = h.engine.snapshot().await.settings;
    assert_eq!(s.general.max_downloads, 6);
    assert_eq!(s.login_hosts.len(), 1);
    assert_eq!((s.login_hosts[0].host.as_str(), s.login_hosts[0].username.as_str()), ("example.test", "alice"));
}

/// `update_settings` never touches the login list; only `set_login` and `remove_login` do.
#[tokio::test]
async fn update_settings_leaves_the_login_list_alone() {
    let h = harness().await;
    h.engine.set_login("example.test".into(), "alice".into(), "pw".into()).await.unwrap();
    let mut s = h.engine.snapshot().await.settings;
    s.login_hosts.clear();
    s.login_hosts.push(LoginHost { host: "other.test".into(), username: "mallory".into() });
    s.general.max_downloads = 5;
    h.engine.update_settings(s).await.unwrap();
    let now = h.engine.snapshot().await.settings;
    assert_eq!(now.general.max_downloads, 5);
    assert_eq!(now.login_hosts.len(), 1);
    assert_eq!(now.login_hosts[0].host, "example.test");
}

#[tokio::test]
async fn proxy_fallback_order() {
    let mut h = harness().await;
    let proxy = TestServer::start_proxy().await;
    // Bound but not listening: connecting is refused, and the port stays taken, so no
    // other server of this test run can end up on it.
    let refusing = tokio::net::TcpSocket::new_v4().unwrap();
    refusing.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let closed = refusing.local_addr().unwrap().port();
    let entry = |port: u16, enabled: bool| ProxyEntry {
        id: 0,
        enabled,
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port,
        username: None,
    };
    let unused = TestServer::start_proxy().await;
    // Added (and so checked) before the proxies are set: the proxies then see only the
    // downloads, which is what is counted here.
    let list = urls(&h, &["a.bin", "b.bin"], 20_000, None);
    h.add("p", &list).await;
    h.settings(|s| {
        s.connection.proxies = vec![
            entry(unused.port(), false),
            entry(closed, true),
            entry(proxy.port(), true),
            entry(unused.port(), true),
        ]
    })
    .await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), pattern_bytes(20_000, 1));
    let hits = h.server.hits("/a.bin") + h.server.hits("/b.bin");
    assert_eq!(proxy.requests(), hits, "every request went through the reachable proxy");
    assert!(hits >= 2);
    assert_eq!(unused.requests(), 0, "a disabled or later proxy is not used");
}

// ---------------------------------------------------------------- persistence

/// What must survive a restart of a link: everything but live transfer figures and state.
fn lasting(l: &LinkInfo) -> (LinkId, PackageId, String, String, bool, Priority, String) {
    (l.id, l.package_id, l.url.clone(), l.name.clone(), l.enabled, l.priority, l.comment.clone())
}

#[tokio::test]
async fn survives_kill() {
    let mut h = harness().await;
    const LEN: usize = 800_000;
    let url = h.file("/k.bin", LEN, 8, Some(200_000));
    let (_, l) = h.add("kill", &[url, h.file("/second.bin", 1_000, 2, None)]).await;
    h.engine.set_priority(links(&[&l[1]]), Priority::Lowest).await;
    h.settings(|s| s.general.max_downloads = 1).await;
    h.engine.start().await;
    // Past the first state-file flush (once a second), so there is progress to resume.
    h.until("well under way", |s| link_in(s, l[0].id).bytes_loaded >= LEN as u64 * 3 / 8).await;
    let before = h.engine.snapshot().await;
    h.engine.abort_for_tests().await;
    let target = h.target("k.bin");
    assert!(part(&target).exists());

    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let mut rx = engine.subscribe();
    let after = engine.snapshot().await;
    assert_eq!(after.packages, before.packages);
    let lasting_before: Vec<_> = before.links.iter().map(lasting).collect();
    let lasting_after: Vec<_> = after.links.iter().map(lasting).collect();
    assert_eq!(lasting_after, lasting_before);
    assert_eq!(state_of(&after, l[0].id), LinkState::Queued);
    assert_eq!(after.run_state, RunState::Stopped);
    assert_eq!(after.settings.general.max_downloads, 1);

    let served = h.server.bytes_served("/k.bin");
    engine.start().await;
    until_on(&engine, &mut rx, "finished after restart", all_finished).await;
    assert_eq!(std::fs::read(&target).unwrap(), pattern_bytes(LEN, 8));
    let second_run = h.server.bytes_served("/k.bin") - served;
    assert!(second_run < LEN as u64, "resumed: fetched {second_run} of {LEN}");
    engine.shutdown().await;
}

#[tokio::test]
async fn shutdown_saves_everything_and_releases_the_folder() {
    let mut h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin"], 4_000, None);
    let (p, l) = h.add("kept", &list).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    // Bytes must arrive continuously, so the last progress tick before the shutdown is
    // always behind what is on disk: a steady 20 MB/s from the limiter, in 16 KiB grants.
    const SLOW_LEN: usize = 20 * 1024 * 1024;
    h.settings(|s| {
        s.general.speed_limit_bps = Some(20 * 1024 * 1024);
        s.general.speed_limit_enabled = true;
    })
    .await;
    let slow = h.file("/slow.bin", SLOW_LEN, 3, None);
    let (_, s) = h.add("running", &[slow]).await;
    h.engine.update_link(LinkPatch { id: l[1].id, name: None, comment: Some("remember".into()) }).await;
    h.engine.move_items(pkgs(&[&p]), MoveTarget::Bottom).await;
    h.engine.start().await;
    h.until("downloading", |snap| link_in(snap, s[0].id).bytes_loaded > 0).await;
    let before = h.engine.snapshot().await;
    h.engine.shutdown().await;
    // After shutdown, calls do nothing and do not hang.
    h.engine.start().await;

    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let after = engine.snapshot().await;
    assert_eq!(after.packages, before.packages);
    assert_eq!(
        after.links.iter().map(lasting).collect::<Vec<_>>(),
        before.links.iter().map(lasting).collect::<Vec<_>>()
    );
    assert_eq!(state_of(&after, l[0].id), LinkState::Finished);
    assert_eq!(state_of(&after, s[0].id), LinkState::Queued, "a stopped transfer is queued again");
    // What shutdown guarantees: the stored count is exactly what the stopped transfer
    // left on disk, as its `.part.state` records it, not the last progress tick.
    let state = std::fs::read(part_state(&h.target("slow.bin"))).expect(".part.state is kept");
    let state: TransferState = serde_json::from_slice(&state).unwrap();
    let loaded = link_in(&after, s[0].id).bytes_loaded;
    assert!(loaded > 0 && loaded < SLOW_LEN as u64, "{loaded}");
    assert_eq!(loaded, state.done(), "stored progress matches the bytes on disk");
    assert!(link_in(&after, l[0].id).finished_at.is_some());
    engine.shutdown().await;
}

#[tokio::test]
async fn startup_problems_become_warnings_and_defaults_are_filled_in() {
    let data = TempDir::new().unwrap();
    let dir = data.path().join("engine");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
    let downloads = data.path().join("dl");
    let engine = Engine::open(config(&dir, &downloads, Arc::new(MemorySecrets::default())))
        .await
        .unwrap();
    let snap = engine.snapshot().await;
    assert_eq!(snap.warnings.len(), 1, "{:?}", snap.warnings);
    assert!(snap.warnings[0].contains("settings"), "{:?}", snap.warnings);
    assert_eq!(snap.settings.general.download_dir, downloads.display().to_string());
    engine.shutdown().await;
    // The filled-in folder was saved.
    let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    let saved: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved.general.download_dir, downloads.display().to_string());
}

#[tokio::test]
async fn open_fails_when_the_data_folder_is_unusable() {
    let data = TempDir::new().unwrap();
    let not_a_folder = data.path().join("file");
    std::fs::write(&not_a_folder, "x").unwrap();
    let result = Engine::open(config(&not_a_folder, data.path(), Arc::new(MemorySecrets::default()))).await;
    let error = result.err().expect("open must fail");
    assert!(!error.to_string().is_empty());
}

#[tokio::test]
async fn autostart_on_launch_starts_the_queue() {
    let h = harness().await;
    let url = h.file("/auto.bin", 5_000, 4, None);
    h.add("auto", &[url]).await;
    h.settings(|s| s.general.autostart_on_launch = true).await;
    h.engine.shutdown().await;
    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let mut rx = engine.subscribe();
    until_on(&engine, &mut rx, "finished without start", all_finished).await;
    assert_eq!(std::fs::read(h.target("auto.bin")).unwrap(), pattern_bytes(5_000, 4));
    engine.shutdown().await;
}

#[tokio::test]
async fn links_sharing_a_target_never_run_together() {
    let h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 3;
        s.general.max_per_host = 3;
        s.general.file_exists = FileExistsPolicy::Rename;
    })
    .await;
    let url = h.file("/same.bin", 60_000, 5, Some(60_000));
    // The grabber keeps one link per URL and unique names within a package, so the
    // second is the same file by another URL (the query is not part of the server's
    // path), in another package saved to the same folder.
    let (_, first) = h.add("twice", std::slice::from_ref(&url)).await;
    let (_, second) = h.add("twice again", &[format!("{url}?again")]).await;
    let l = [first[0].clone(), second[0].clone()];
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut seen = HashMap::new();
    let mut together = false;
    wait_for(&mut rx, |e| {
        track(&mut seen, e);
        together |= seen.values().filter(|s| **s == LinkState::Downloading).count() > 1;
        matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))
    })
    .await;
    assert!(!together, "both links downloaded into one file at once");
    assert_eq!(h.server.max_parallel("/same.bin"), 1);
    let snap = h.engine.snapshot().await;
    assert!(all_finished(&snap), "{:?}", states(&snap));
    // The second found the first one's file and took a free name.
    assert_eq!(link_in(&snap, l[1].id).name, "same (2).bin");
    assert_eq!(std::fs::read(h.target("same (2).bin")).unwrap(), pattern_bytes(60_000, 5));
}

// ---------------------------------------------------------------- files follow the list

/// The next `Notice::Warning` text.
async fn next_warning(rx: &mut Receiver<EngineEvent>) -> String {
    let e = wait_for(rx, |e| matches!(e, EngineEvent::Notice(Notice::Warning { .. }))).await;
    let EngineEvent::Notice(Notice::Warning { text }) = e else { unreachable!() };
    text
}

fn folder_patch(id: PackageId, folder: &Path) -> PackagePatch {
    PackagePatch {
        id,
        name: None,
        save_to: Some(folder.display().to_string()),
        comment: None,
        archive_password: None,
        auto_extract: None,
    }
}

#[tokio::test]
async fn changing_package_folder_moves_a_running_download() {
    let mut h = harness().await;
    const LEN: usize = 600_000;
    let url = h.file("/r.bin", LEN, 5, Some(300_000));
    let (p, l) = h.add("p", &[url]).await;
    h.engine.start().await;
    h.until("a quarter loaded", |s| link_in(s, l[0].id).bytes_loaded >= LEN as u64 / 4).await;
    let served_before = h.server.bytes_served("/r.bin");
    let moved = h.downloads.join("moved");
    h.engine.update_package(folder_patch(p.id, &moved)).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.packages[0].save_to, moved.display().to_string());
    h.until("finished in the new folder", all_finished).await;
    assert_eq!(std::fs::read(moved.join("r.bin")).unwrap(), pattern_bytes(LEN, 5));
    let old = h.target("r.bin");
    assert!(!old.exists() && !part(&old).exists() && !part_state(&old).exists());
    let again = h.server.bytes_served("/r.bin") - served_before;
    assert!(again < LEN as u64, "fetched {again} of {LEN} again: the .part was not moved");
}

#[tokio::test]
async fn renaming_a_finished_link_renames_its_file() {
    let mut h = harness().await;
    let (_, l) = h.add("p", &[h.file("/a.bin", 5_000, 1, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    h.engine.update_link(LinkPatch { id: l[0].id, name: Some("renamed.bin".into()), comment: None }).await;
    assert_eq!(link_in(&h.engine.snapshot().await, l[0].id).name, "renamed.bin");
    assert!(!h.target("a.bin").exists());
    assert_eq!(std::fs::read(h.target("renamed.bin")).unwrap(), pattern_bytes(5_000, 1));
    // Reset now acts on the new name.
    h.engine.reset(links(&[&l[0]])).await;
    assert!(!h.target("renamed.bin").exists());
}

#[tokio::test]
async fn moving_a_partial_link_into_another_folder_moves_part_and_state() {
    let mut h = harness().await;
    const LEN: usize = 400_000;
    let url = h.file("/m.bin", LEN, 6, Some(200_000));
    let (_, l) = h.add("p", &[url]).await;
    h.engine.start().await;
    h.until("some loaded", |s| link_in(s, l[0].id).bytes_loaded >= LEN as u64 / 4).await;
    h.engine.stop().await;
    let old = h.target("m.bin");
    assert!(part(&old).exists() && part_state(&old).exists());

    let other = h.downloads.join("other");
    add_direct(
        &h,
        AddLinksRequest {
            text: h.file("/q.bin", 1_000, 7, None),
            save_to: Some(other.display().to_string()),
            package_name: Some("q".into()),
            archive_password: None,
            priority: Priority::Default,
            auto_extract: None,
            auto_start: false,
        },
    )
    .await;
    let q = package_named(&h.engine.snapshot().await, "q").id;
    h.engine.move_items(links(&[&l[0]]), MoveTarget::IntoPackage { package: q, index: 0 }).await;
    let new = other.join("m.bin");
    assert!(part(&new).exists() && part_state(&new).exists(), "both moved");
    assert!(!part(&old).exists() && !part_state(&old).exists());
    assert_eq!(link_in(&h.engine.snapshot().await, l[0].id).package_id, q);

    let served = h.server.bytes_served("/m.bin");
    h.engine.start().await;
    h.until("finished there", all_finished).await;
    assert_eq!(std::fs::read(&new).unwrap(), pattern_bytes(LEN, 6));
    assert!(h.server.bytes_served("/m.bin") - served < LEN as u64, "resumed from the moved .part");
}

#[tokio::test]
async fn a_taken_destination_changes_nothing_and_warns() {
    let mut h = harness().await;
    let (p, l) = h.add("p", &[h.file("/a.bin", 3_000, 1, None), h.file("/b.bin", 3_000, 2, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    // Only b's name is taken at the destination: the package change is all or nothing.
    let dest = h.downloads.join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("b.bin"), b"someone else's").unwrap();
    let mut rx = h.engine.subscribe();
    h.engine.update_package(folder_patch(p.id, &dest)).await;
    let text = next_warning(&mut rx).await;
    assert!(text.contains("b.bin"), "{text}");
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.packages[0].save_to, h.downloads.display().to_string());
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), pattern_bytes(3_000, 1));
    assert_eq!(std::fs::read(h.target("b.bin")).unwrap(), pattern_bytes(3_000, 2));
    assert!(!dest.join("a.bin").exists(), "a was moved back");
    assert_eq!(std::fs::read(dest.join("b.bin")).unwrap(), b"someone else's");

    // Same for a link rename onto an existing name.
    h.engine.update_link(LinkPatch { id: l[0].id, name: Some("b.bin".into()), comment: None }).await;
    let text = next_warning(&mut rx).await;
    assert!(text.contains("b.bin"), "{text}");
    assert_eq!(link_in(&h.engine.snapshot().await, l[0].id).name, "a.bin");
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), pattern_bytes(3_000, 1));
}

#[tokio::test]
async fn reset_and_remove_after_a_folder_change_use_the_new_location() {
    let mut h = harness().await;
    let (p, l) = h.add("p", &[h.file("/a.bin", 3_000, 1, None), h.file("/b.bin", 3_000, 2, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    let moved = h.downloads.join("moved");
    h.engine.update_package(folder_patch(p.id, &moved)).await;
    assert!(moved.join("a.bin").exists() && moved.join("b.bin").exists());
    assert!(!h.target("a.bin").exists() && !h.target("b.bin").exists());
    h.engine.reset(links(&[&l[0]])).await;
    assert!(!moved.join("a.bin").exists());
    h.engine.remove(links(&[&l[1]]), RemoveMode::WithFiles).await;
    assert!(!moved.join("b.bin").exists());
}

// ---------------------------------------------------------------- review round 1

/// Adds the URLs as one package saved to `folder`.
async fn add_in(h: &Harness, package: &str, urls: &[String], folder: &Path) -> (PackageInfo, Vec<LinkInfo>) {
    add_direct(
        h,
        AddLinksRequest {
            text: urls.join("\n"),
            save_to: Some(folder.display().to_string()),
            package_name: Some(package.to_string()),
            archive_password: None,
            priority: Priority::Default,
            auto_extract: None,
            auto_start: false,
        },
    )
    .await;
    let snap = h.engine.snapshot().await;
    let p = package_named(&snap, package).clone();
    let links = p.links.iter().map(|id| link_in(&snap, *id).clone()).collect();
    (p, links)
}

/// Polls the file system for `path` (bounded), for tests that must act while a move runs.
async fn until_exists(path: &Path) {
    let deadline = Instant::now() + WAIT;
    while !path.exists() {
        assert!(Instant::now() < deadline, "{} never appeared", path.display());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Item 1: split takes files along like every other location change.
#[tokio::test]
async fn split_moves_files_of_links_from_another_folder() {
    let mut h = harness().await;
    const LEN: usize = 400_000;
    let (_, a) = h.add("one", &[h.file("/a.bin", 3_000, 1, None)]).await;
    h.engine.start().await;
    h.until("a finished", all_finished).await;
    let two = h.downloads.join("two");
    let (_, b) = add_in(&h, "two", &[h.file("/b.bin", LEN, 2, Some(200_000))], &two).await;
    h.engine.start().await;
    h.until("b under way", |s| link_in(s, b[0].id).bytes_loaded > 0).await;
    let served = h.server.bytes_served("/b.bin");
    h.engine.split_to_new_package(vec![a[0].id, b[0].id], "split".into()).await;
    let snap = h.engine.snapshot().await;
    let split = package_named(&snap, "split");
    assert_eq!(split.save_to, h.downloads.display().to_string());
    assert_eq!(link_names(&snap, split.id), ["a.bin", "b.bin"]);
    assert!(!part(&two.join("b.bin")).exists(), "the .part followed b");
    h.until("b finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("b.bin")).unwrap(), pattern_bytes(LEN, 2));
    assert!(!two.join("b.bin").exists());
    assert!(h.server.bytes_served("/b.bin") - served < LEN as u64, "b resumed in its new folder");
}

/// Item 2: closing the app completes resets and removals already asked for.
#[tokio::test]
async fn shutdown_finishes_pending_reset_and_remove_cleanups() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 2).await;
    let list = urls(&h, &["r.bin", "x.bin"], 400_000, Some(100_000));
    let (_, l) = h.add("p", &list).await;
    h.engine.start().await;
    h.until("both loading", |s| s.links.iter().all(|l| l.bytes_loaded > 0)).await;
    let (r, x) = (h.target("r.bin"), h.target("x.bin"));
    tokio::join!(
        h.engine.reset(links(&[&l[0]])),
        h.engine.remove(links(&[&l[1]]), RemoveMode::WithFiles),
        h.engine.shutdown()
    );
    for t in [&r, &x] {
        assert!(!part(t).exists() && !part_state(t).exists(), "{} left behind", t.display());
    }
    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let snap = engine.snapshot().await;
    assert_eq!(snap.links.len(), 1);
    assert_eq!(state_of(&snap, l[0].id), LinkState::Queued);
    assert_eq!(link_in(&snap, l[0].id).bytes_loaded, 0);
    engine.shutdown().await;
}

/// Item 2 and 6: a move under way when the app closes is settled: list and disk agree.
#[tokio::test]
async fn shutdown_settles_a_move_in_flight() {
    let mut h = harness().await;
    let (p, _) = h.add("p", &[h.file("/m.bin", 3_000, 3, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    let moved = h.downloads.join("moved");
    tokio::join!(h.engine.update_package(folder_patch(p.id, &moved)), h.engine.shutdown());
    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let snap = engine.snapshot().await;
    let folder = PathBuf::from(&snap.packages[0].save_to);
    assert_eq!(std::fs::read(folder.join("m.bin")).unwrap(), pattern_bytes(3_000, 3));
    let other = if folder == moved { h.downloads.clone() } else { moved.clone() };
    assert!(!other.join("m.bin").exists());
    engine.shutdown().await;
}

/// Item 3: a file the link did not download is the user's; it stays where it is.
#[tokio::test]
async fn relocation_leaves_files_the_link_does_not_own() {
    let mut h = harness().await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    std::fs::write(h.target("u.bin"), b"user").unwrap();
    std::fs::write(h.target("q.bin"), b"user q").unwrap();
    h.settings(|s| s.general.file_exists = FileExistsPolicy::Skip).await;
    let (pu, u) = h.add("skipped", &[h.file("/u.bin", 3_000, 1, None)]).await;
    h.engine.start().await;
    h.until("skipped", |s| matches!(state_of(s, u[0].id), LinkState::Skipped { .. })).await;
    let away = h.downloads.join("away");
    h.engine.update_package(folder_patch(pu.id, &away)).await;
    assert_eq!(std::fs::read(h.target("u.bin")).unwrap(), b"user");
    assert!(!away.join("u.bin").exists());

    // A link waiting for a file-exists answer: the question is withdrawn and asked again
    // (or not) at the new place; here the new place is free, so it downloads there.
    h.settings(|s| s.general.file_exists = FileExistsPolicy::Ask).await;
    let (pq, q) = h.add("asked", &[h.file("/q.bin", 3_000, 2, None)]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let prompt = wait_for(&mut rx, |e| matches!(e, EngineEvent::Prompt(_))).await;
    let EngineEvent::Prompt(UserPrompt { id, .. }) = prompt else { unreachable!() };
    let elsewhere = h.downloads.join("elsewhere");
    h.engine.update_package(folder_patch(pq.id, &elsewhere)).await;
    wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(id)).await;
    h.until("q finished", |s| state_of(s, q[0].id) == LinkState::Finished).await;
    assert_eq!(std::fs::read(elsewhere.join("q.bin")).unwrap(), pattern_bytes(3_000, 2));
    assert_eq!(std::fs::read(h.target("q.bin")).unwrap(), b"user q");
}

/// Item 5: files that cannot be deleted are reported.
#[cfg(windows)]
#[tokio::test]
async fn failed_deletions_are_reported() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut h = harness().await;
    let list = urls(&h, &["gone.bin", "kept.bin"], 3_000, None);
    let (_, l) = h.add("p", &list).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    // No sharing at all: Windows refuses to delete a file opened like this.
    let open = |name: &str| {
        std::fs::OpenOptions::new().read(true).share_mode(0).open(h.target(name)).unwrap()
    };
    let (lock_a, lock_b) = (open("gone.bin"), open("kept.bin"));
    let mut rx = h.engine.subscribe();
    h.engine.remove(links(&[&l[0]]), RemoveMode::WithFiles).await;
    let text = next_warning(&mut rx).await;
    assert!(text.contains("gone.bin"), "{text}");
    h.engine.reset(links(&[&l[1]])).await;
    let text = next_warning(&mut rx).await;
    assert!(text.contains("kept.bin"), "{text}");
    let snap = h.engine.snapshot().await;
    assert!(matches!(state_of(&snap, l[1].id), LinkState::Failed { .. }));
    drop((lock_a, lock_b));
}

/// Item 6: the engine keeps answering while a slow move runs; only a command about the
/// moving link waits for it.
#[tokio::test]
async fn engine_answers_while_files_move() {
    let mut h = harness().await;
    const LEN: usize = 3 * 1024 * 1024;
    let (p, l) = h.add("big", &[h.file("/big.bin", LEN, 4, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    let (other, _) = h.add("other", &[h.file("/o.bin", 1_000, 5, None)]).await;
    let _slow = fault::slow_copy(&h.target("big.bin"), Duration::from_millis(800));
    let dest = h.downloads.join("dest");
    let engine = h.engine.clone();
    let moving = tokio::spawn(async move { engine.update_package(folder_patch(p.id, &dest)).await });
    until_exists(&h.downloads.join("dest").join("big.bin")).await;

    let quick = Instant::now();
    h.engine.set_priority(pkgs(&[&other]), Priority::Higher).await;
    h.engine.set_paused(true).await;
    h.engine.stop().await;
    h.add("more", &[h.file("/m.bin", 1_000, 6, None)]).await;
    assert!(quick.elapsed() < Duration::from_millis(500), "commands waited for the move");
    assert!(!moving.is_finished(), "the move should still be running");

    // About the moving link: waits for the move, then runs.
    let touching = h.engine.update_link(LinkPatch { id: l[0].id, name: None, comment: Some("x".into()) });
    assert!(tokio::time::timeout(Duration::from_millis(300), touching).await.is_err());
    moving.await.unwrap();
    let snap = h.until("comment applied", |s| link_in(s, l[0].id).comment == "x").await;
    assert_eq!(snap.packages[0].save_to, h.downloads.join("dest").display().to_string());
    assert_eq!(std::fs::read(h.downloads.join("dest").join("big.bin")).unwrap(), pattern_bytes(LEN, 4));
}

/// Item 6: closing during a copy stops it; the source stays and the change is not made.
#[tokio::test]
async fn shutdown_cancels_a_slow_copy() {
    let h = harness().await;
    const LEN: usize = 5 * 1024 * 1024;
    let (p, _) = h.add("big", &[h.file("/big.bin", LEN, 7, None)]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    until_on(&h.engine, &mut rx, "finished", all_finished).await;
    let _slow = fault::slow_copy(&h.target("big.bin"), Duration::from_millis(800));
    let dest = h.downloads.join("dest");
    let engine = h.engine.clone();
    let patch = folder_patch(p.id, &dest);
    let moving = tokio::spawn(async move { engine.update_package(patch).await });
    until_exists(&dest.join("big.bin")).await;
    let closing = Instant::now();
    h.engine.shutdown().await;
    assert!(closing.elapsed() < Duration::from_secs(2), "shutdown waited for the whole copy");
    let _ = moving.await;
    assert_eq!(std::fs::read(h.target("big.bin")).unwrap(), pattern_bytes(LEN, 7));
    assert!(!dest.join("big.bin").exists(), "the partial copy is removed");
    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    assert_eq!(engine.snapshot().await.packages[0].save_to, h.downloads.display().to_string());
    engine.shutdown().await;
}

/// Item 7: a hand-stopped link keeps its package from counting as finished.
#[tokio::test]
async fn package_finished_waits_for_stopped_links() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 2).await;
    let slow = h.file("/slow.bin", 400_000, 1, Some(50_000));
    let quick = h.file("/quick.bin", 30_000, 2, Some(60_000));
    let (_, l) = h.add("pk", &[slow, quick]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    h.until("slow loading", |s| link_in(s, l[0].id).bytes_loaded > 0).await;
    h.engine.stop_items(links(&[&l[0]])).await;
    let mut notices = Vec::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::Notice(n) = e {
            notices.push(n.clone());
        }
        *e == EngineEvent::RunStateChanged(RunState::Stopped)
    })
    .await;
    assert_eq!(state_of(&h.engine.snapshot().await, l[1].id), LinkState::Finished);
    assert!(!notices.contains(&Notice::PackageFinished { name: "pk".into() }), "{notices:?}");
    // Once the stopped link finishes too, the package is finished.
    h.engine.start().await;
    wait_for(&mut rx, |e| *e == EngineEvent::Notice(Notice::PackageFinished { name: "pk".into() })).await;
}

/// Item 8: `retry_scale_ms` is the first retry wait.
#[tokio::test]
async fn retry_wait_uses_the_configured_base() {
    const BASE_MS: u64 = 400;
    let h = harness_with(BASE_MS).await;
    let b = Behaviour { fail_first: 1, ..Behaviour::default() };
    let url = h.server.add_file("/once.bin", pattern_bytes(2_000, 3), b);
    let (_, l) = h.add("p", &[url]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut waiting_at = None;
    let mut resumed_at = None;
    wait_for(&mut rx, |e| {
        if let EngineEvent::LinksUpserted(ls) = e {
            for x in ls.iter().filter(|x| x.id == l[0].id) {
                match x.state {
                    LinkState::Waiting { .. } if waiting_at.is_none() => waiting_at = Some(Instant::now()),
                    LinkState::Downloading if waiting_at.is_some() && resumed_at.is_none() => {
                        resumed_at = Some(Instant::now())
                    }
                    _ => {}
                }
            }
        }
        resumed_at.is_some()
    })
    .await;
    let waited = resumed_at.unwrap() - waiting_at.unwrap();
    // Timers may fire a little early on Windows; well above the 10 ms test default.
    assert!(waited >= Duration::from_millis(BASE_MS * 3 / 4), "waited only {waited:?}");
}

/// Item 9: a folder change that cannot move the files applies none of the patch.
#[tokio::test]
async fn failed_folder_move_applies_no_part_of_the_patch() {
    let mut h = harness().await;
    let (p, _) = h.add("p", &[h.file("/a.bin", 3_000, 1, None)]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    let dest = h.downloads.join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("a.bin"), b"taken").unwrap();
    let before = h.engine.snapshot().await.packages[0].clone();
    let mut rx = h.engine.subscribe();
    h.engine
        .update_package(PackagePatch {
            id: p.id,
            name: Some("renamed".into()),
            save_to: Some(dest.display().to_string()),
            comment: Some("note".into()),
            archive_password: Some(Some("pw".into())),
            auto_extract: Some(false),
        })
        .await;
    next_warning(&mut rx).await;
    let after = h.engine.snapshot().await.packages[0].clone();
    assert_eq!(after, before, "nothing of the patch applied");
    assert_eq!(after.id, p.id);
}

// ---------------------------------------------------------------- review round 2

/// The notices seen until the run stops.
async fn notices_until_stopped(rx: &mut Receiver<EngineEvent>) -> Vec<Notice> {
    let mut notices = Vec::new();
    wait_for(rx, |e| {
        if let EngineEvent::Notice(n) = e {
            notices.push(n.clone());
        }
        *e == EngineEvent::RunStateChanged(RunState::Stopped)
    })
    .await;
    notices
}

fn finished_count(notices: &[Notice], name: &str) -> usize {
    notices.iter().filter(|n| **n == Notice::PackageFinished { name: name.into() }).count()
}

/// A: a package whose last link is skipped by the exists policy is finished; a link
/// skipped later does not announce the same package again.
#[tokio::test]
async fn package_finished_when_the_last_link_is_skipped() {
    let h = harness().await;
    h.settings(|s| {
        s.general.max_downloads = 1;
        s.general.file_exists = FileExistsPolicy::Skip;
    })
    .await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    for n in ["b.bin", "c.bin"] {
        std::fs::write(h.target(n), b"there").unwrap();
    }
    let list = urls(&h, &["a.bin", "b.bin", "c.bin"], 3_000, None);
    let (_, l) = h.add("pk", &list).await;
    h.engine.set_enabled(links(&[&l[2]]), false).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let notices = notices_until_stopped(&mut rx).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Finished);
    assert!(matches!(state_of(&snap, l[1].id), LinkState::Skipped { .. }));
    assert_eq!(finished_count(&notices, "pk"), 1, "{notices:?}");

    // c is skipped later: the finished links are the same, so no second notice.
    h.engine.set_enabled(links(&[&l[2]]), true).await;
    h.engine.start().await;
    let notices = notices_until_stopped(&mut rx).await;
    assert!(matches!(state_of(&h.engine.snapshot().await, l[2].id), LinkState::Skipped { .. }));
    assert_eq!(finished_count(&notices, "pk"), 0, "{notices:?}");
}

/// A: answering a file-exists prompt with Skip for the last link finishes the package.
#[tokio::test]
async fn package_finished_when_the_last_link_is_skipped_by_answer() {
    let h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    std::fs::write(h.target("b.bin"), b"there").unwrap();
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    h.add("pk", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut notices = Vec::new();
    let prompt = wait_for(&mut rx, |e| {
        if let EngineEvent::Notice(n) = e {
            notices.push(n.clone());
        }
        matches!(e, EngineEvent::Prompt(_))
    })
    .await;
    let EngineEvent::Prompt(UserPrompt { id, .. }) = prompt else { unreachable!() };
    h.engine.answer_prompt(id, PromptAnswer::Skip).await;
    notices.extend(notices_until_stopped(&mut rx).await);
    assert_eq!(finished_count(&notices, "pk"), 1, "{notices:?}");
}

/// A: nothing finished, nothing to announce.
#[tokio::test]
async fn package_of_only_skipped_links_is_not_finished() {
    let h = harness().await;
    h.settings(|s| s.general.file_exists = FileExistsPolicy::Skip).await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    for n in ["a.bin", "b.bin"] {
        std::fs::write(h.target(n), b"there").unwrap();
    }
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    h.add("pk", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let notices = notices_until_stopped(&mut rx).await;
    assert_eq!(finished_count(&notices, "pk"), 0, "{notices:?}");
}

/// Makes copying `path` slow in both directions of a move between `from` and `to`, as
/// if the two folders were on different volumes.
fn slow_both_ways(from: &Path, to: &Path, pause: Duration) -> Vec<fault::SlowCopyGuard> {
    vec![fault::slow_copy(from, pause), fault::slow_copy(to, pause)]
}

/// B: two files cross volumes; the cancel lands on the second. Nothing is copied back:
/// the first source was never deleted, so shutdown returns promptly.
#[tokio::test]
async fn cancelled_copy_of_two_files_copies_nothing_back() {
    let mut h = harness().await;
    const LEN: usize = 3 * 1024 * 1024;
    let list = urls(&h, &["one.bin", "two.bin"], LEN, None);
    let (p, _) = h.add("pk", &list).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    let dest = h.downloads.join("dest");
    let pause = Duration::from_millis(400);
    let mut guards = slow_both_ways(&h.target("one.bin"), &dest.join("one.bin"), pause);
    guards.extend(slow_both_ways(&h.target("two.bin"), &dest.join("two.bin"), pause));
    let engine = h.engine.clone();
    let patch = folder_patch(p.id, &dest);
    let moving = tokio::spawn(async move { engine.update_package(patch).await });
    until_exists(&dest.join("two.bin")).await;
    assert!(h.target("one.bin").exists(), "a source was deleted before every copy was done");
    let closing = Instant::now();
    h.engine.shutdown().await;
    let took = closing.elapsed();
    let _ = moving.await;
    assert!(took < Duration::from_secs(2), "shutdown took {took:?}: a file was copied back");
    for (i, n) in ["one.bin", "two.bin"].iter().enumerate() {
        assert_eq!(std::fs::read(h.target(n)).unwrap(), pattern_bytes(LEN, i as u8 + 1));
        assert!(!dest.join(n).exists(), "{n}: destination copy left behind");
    }
    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    assert_eq!(engine.snapshot().await.packages[0].save_to, h.downloads.display().to_string());
    engine.shutdown().await;
}

/// B: one link; its `.part` has crossed when the cancel lands on its `.part.state`.
#[tokio::test]
async fn cancelled_copy_of_part_and_state_keeps_both_in_place() {
    let mut h = harness().await;
    const LEN: usize = 4 * 1024 * 1024;
    let url = h.file("/p.bin", LEN, 3, Some(1024 * 1024));
    let (p, l) = h.add("pk", &[url]).await;
    h.engine.start().await;
    h.until("over a block", |s| link_in(s, l[0].id).bytes_loaded > 1024 * 1024).await;
    h.engine.stop().await;
    let (src, dst) = (h.target("p.bin"), h.downloads.join("dest").join("p.bin"));
    let (part_bytes, state_bytes) = (std::fs::read(part(&src)).unwrap(), std::fs::read(part_state(&src)).unwrap());
    let pause = Duration::from_millis(600);
    let mut guards = slow_both_ways(&part(&src), &part(&dst), pause);
    guards.extend(slow_both_ways(&part_state(&src), &part_state(&dst), pause));
    let engine = h.engine.clone();
    let patch = folder_patch(p.id, &h.downloads.join("dest"));
    let moving = tokio::spawn(async move { engine.update_package(patch).await });
    until_exists(&part_state(&dst)).await;
    assert!(part(&src).exists(), "the .part was deleted before its state was copied");
    let closing = Instant::now();
    h.engine.shutdown().await;
    let took = closing.elapsed();
    let _ = moving.await;
    assert!(took < Duration::from_secs(2), "shutdown took {took:?}: the .part was copied back");
    assert_eq!(std::fs::read(part(&src)).unwrap(), part_bytes);
    assert_eq!(std::fs::read(part_state(&src)).unwrap(), state_bytes);
    assert!(!part(&dst).exists() && !part_state(&dst).exists());
}

/// C: a reset and a removal issued while a move holds their links still happen when
/// the app closes right after.
#[tokio::test]
async fn shutdown_runs_commands_waiting_for_a_move() {
    let mut h = harness().await;
    const BIG: usize = 3 * 1024 * 1024;
    let big = h.file("/big.bin", BIG, 1, None);
    let x = h.file("/x.bin", 3_000, 2, None);
    let r = h.file("/r.bin", 400_000, 3, Some(100_000));
    let (p, l) = h.add("pk", &[big, x, r]).await;
    h.engine.start().await;
    h.until("big and x done, r under way", |s| {
        state_of(s, l[0].id) == LinkState::Finished
            && state_of(s, l[1].id) == LinkState::Finished
            && link_in(s, l[2].id).bytes_loaded > 0
    })
    .await;
    h.engine.stop().await;
    assert!(part(&h.target("r.bin")).exists());
    let dest = h.downloads.join("dest");
    let _slow = slow_both_ways(&h.target("big.bin"), &dest.join("big.bin"), Duration::from_millis(800));
    let engine = h.engine.clone();
    let patch = folder_patch(p.id, &dest);
    let moving = tokio::spawn(async move { engine.update_package(patch).await });
    until_exists(&dest.join("big.bin")).await;
    tokio::join!(
        h.engine.reset(links(&[&l[2]])),
        h.engine.remove(links(&[&l[1]]), RemoveMode::WithFiles),
        h.engine.shutdown()
    );
    let _ = moving.await;

    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let snap = engine.snapshot().await;
    let folder = PathBuf::from(&snap.packages[0].save_to);
    assert!(snap.links.iter().all(|x| x.id != l[1].id), "the removal happened");
    assert!(!folder.join("x.bin").exists() && !dest.join("x.bin").exists(), "x.bin deleted");
    assert_eq!(state_of(&snap, l[2].id), LinkState::Queued);
    assert_eq!(link_in(&snap, l[2].id).bytes_loaded, 0);
    assert!(!part(&folder.join("r.bin")).exists() && !part(&dest.join("r.bin")).exists());
    engine.shutdown().await;
}

// ---------------------------------------------------------------- review round 3

/// Every notice until the run stops, for a package name.
async fn finished_notices(rx: &mut Receiver<EngineEvent>, name: &str) -> usize {
    finished_count(&notices_until_stopped(rx).await, name)
}

/// 1: a reset and fresh download of a finished single-link package is announced again.
#[tokio::test]
async fn reset_and_download_again_announces_again() {
    let h = harness().await;
    let (_, l) = h.add("pk", &[h.file("/a.bin", 3_000, 1, None)]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let first = finished_notices(&mut rx, "pk").await;
    h.engine.reset(links(&[&l[0]])).await;
    h.engine.start().await;
    let second = finished_notices(&mut rx, "pk").await;
    assert_eq!((first, second), (1, 1));
}

/// 2: the same with two links reset and downloaded again.
#[tokio::test]
async fn reset_of_a_whole_package_announces_again() {
    let h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    let (p, _) = h.add("pk", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let first = finished_notices(&mut rx, "pk").await;
    h.engine.reset(pkgs(&[&p])).await;
    h.engine.start().await;
    let second = finished_notices(&mut rx, "pk").await;
    assert_eq!((first, second), (1, 1));
}

/// 4: the announcement is kept across a restart; opening announces nothing.
#[tokio::test]
async fn a_restart_does_not_announce_again() {
    let h = harness().await;
    h.settings(|s| s.general.file_exists = FileExistsPolicy::Skip).await;
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    let (_, l) = h.add("pk", &list).await;
    h.engine.set_enabled(links(&[&l[1]]), false).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_notices(&mut rx, "pk").await, 1);
    h.engine.shutdown().await;
    // b's file is already there, so once enabled it is skipped.
    std::fs::write(h.target("b.bin"), b"there").unwrap();

    let dir = h.data.path().join("engine");
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let mut rx = engine.subscribe();
    engine.set_enabled(links(&[&l[1]]), true).await;
    engine.start().await;
    let notices = notices_until_stopped(&mut rx).await;
    assert!(matches!(state_of(&engine.snapshot().await, l[1].id), LinkState::Skipped { .. }));
    assert_eq!(finished_count(&notices, "pk"), 0, "{notices:?}");
    engine.shutdown().await;

    // Opening alone announces nothing.
    let engine = Engine::open(config(&dir, &h.downloads, h.secrets.clone())).await.unwrap();
    let mut rx = engine.subscribe();
    engine.start().await;
    let notices = notices_until_stopped(&mut rx).await;
    assert!(!notices.iter().any(|n| matches!(n, Notice::PackageFinished { .. })), "{notices:?}");
    engine.shutdown().await;
}

/// 5: removing or disabling the failed link that kept a package from being complete
/// announces it, once.
#[tokio::test]
async fn removing_or_disabling_the_blocking_link_announces_the_package() {
    let mut h = harness().await;
    for (name, disable) in [("by remove", false), ("by disable", true)] {
        let good = h.file(&format!("/{}-ok.bin", disable), 3_000, 1, None);
        // There when checked (so it reaches Downloads), gone when downloaded.
        let missing = h.file(&format!("/{}-missing.bin", disable), 1_000, 2, None);
        let (_, l) = h.add(name, &[good, missing]).await;
        h.server.remove(&format!("/{}-missing.bin", disable));
        let mut rx = h.engine.subscribe();
        h.engine.start().await;
        let notices = notices_until_stopped(&mut rx).await;
        assert_eq!(finished_count(&notices, name), 0, "{notices:?}");
        assert!(notices.iter().any(|n| matches!(n, Notice::PackageFailed { .. })), "{notices:?}");
        if disable {
            h.engine.set_enabled(links(&[&l[1]]), false).await;
        } else {
            h.engine.remove(links(&[&l[1]]), RemoveMode::ListOnly).await;
        }
        let event = Notice::PackageFinished { name: name.into() };
        wait_for(&mut rx, |e| *e == EngineEvent::Notice(event.clone())).await;
        // Doing it again changes nothing: no second notice.
        h.engine.set_enabled(links(&[&l[1]]), false).await;
        h.engine.set_priority(links(&[&l[0]]), Priority::Higher).await;
        let later: Vec<EngineEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(!later.contains(&EngineEvent::Notice(event)), "{later:?}");
        h.until("stopped", |s| s.run_state == RunState::Stopped).await;
    }
}

/// 6: a finished link moved into an otherwise complete package announces that package.
#[tokio::test]
async fn a_finished_link_moved_in_announces_the_package() {
    let h = harness().await;
    let (q, _) = h.add("target", &[h.file("/q.bin", 3_000, 1, None)]).await;
    let (_, m) = h.add("source", &[h.file("/m.bin", 3_000, 2, None)]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_notices(&mut rx, "target").await, 1);
    h.engine.move_items(links(&[&m[0]]), MoveTarget::IntoPackage { package: q.id, index: 1 }).await;
    let notices: Vec<EngineEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    let announced = notices
        .iter()
        .filter(|e| **e == EngineEvent::Notice(Notice::PackageFinished { name: "target".into() }))
        .count();
    assert_eq!(announced, 1, "{notices:?}");
    let snap = h.engine.snapshot().await;
    assert_eq!(link_names(&snap, q.id), ["q.bin", "m.bin"]);
}

// ---------------------------------------------------------------- review round 4

/// Names of the `PackageFinished` notices already delivered to `rx`, in order. Call it
/// after an awaited command: its events are out before it answers.
fn finished_names_so_far(rx: &mut Receiver<EngineEvent>) -> Vec<String> {
    let mut names = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(EngineEvent::Notice(Notice::PackageFinished { name })) => names.push(name),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return names,
        }
    }
}

/// Names of the `PackageFinished` notices until the run stops, in order.
async fn finished_names_until_stopped(rx: &mut Receiver<EngineEvent>) -> Vec<String> {
    let notices = notices_until_stopped(rx).await;
    notices
        .into_iter()
        .filter_map(|n| match n {
            Notice::PackageFinished { name } => Some(name),
            _ => None,
        })
        .collect()
}

/// One single-link package per name, each file `<name>.bin`.
async fn single_link_packages(h: &Harness, names: &[&str]) -> Vec<PackageInfo> {
    let mut packages = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let url = h.file(&format!("/{name}.bin"), 3_000, i as u8 + 1, None);
        packages.push(h.add(name, &[url]).await.0);
    }
    packages
}

/// a: one Merge command is one announcement, under the name the merge gave.
#[tokio::test]
async fn merging_three_finished_packages_announces_once_with_the_new_name() {
    let h = harness().await;
    let p = single_link_packages(&h, &["one", "two", "three"]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await.len(), 3);
    h.engine.merge_packages(pkgs(&[&p[0], &p[1], &p[2]]), "merged".into()).await;
    assert_eq!(finished_names_so_far(&mut rx), ["merged"]);
    let snap = h.engine.snapshot().await;
    assert_eq!(link_names(&snap, p[0].id), ["one.bin", "two.bin", "three.bin"]);
}

/// b: a merge that leaves the package incomplete announces nothing; the package is
/// announced once, when its queued links have finished.
#[tokio::test]
async fn merging_finished_and_queued_packages_announces_only_when_all_finished() {
    let h = harness().await;
    let mut p = single_link_packages(&h, &["one", "two"]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await.len(), 2);
    // Added while stopped: its link stays queued.
    let url = h.file("/three.bin", 3_000, 3, None);
    p.push(h.add("three", &[url]).await.0);
    h.engine.merge_packages(pkgs(&[&p[0], &p[1], &p[2]]), "merged".into()).await;
    assert_eq!(finished_names_so_far(&mut rx), [""; 0]);
    assert_eq!(count_in(&h.engine.snapshot().await, &LinkState::Queued), 1);
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await, ["merged"]);
    assert!(all_finished(&h.engine.snapshot().await));
}

/// c: the two-package merge announces once as well, under the new name.
#[tokio::test]
async fn merging_two_finished_packages_announces_once_with_the_new_name() {
    let h = harness().await;
    let p = single_link_packages(&h, &["one", "two"]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await.len(), 2);
    h.engine.merge_packages(pkgs(&[&p[0], &p[1]]), "merged".into()).await;
    assert_eq!(finished_names_so_far(&mut rx), ["merged"]);
}

/// Writes the lists straight into the store (the grabber is filled by a later task) and
/// opens an engine on them.
async fn engine_on(data: &TempDir, packages: Vec<PackageInfo>, links: Vec<LinkInfo>) -> Engine {
    let dir = data.path().join("engine");
    {
        let store = Store::open(&dir).unwrap();
        let changes = ChangeSet {
            upsert_links: links,
            // One package per list in these tests, so every position is the first.
            upsert_packages: packages.into_iter().map(|p| (p, 0)).collect(),
            ..ChangeSet::default()
        };
        store.save_batch(&changes).unwrap();
    }
    Engine::open(config(&dir, &data.path().join("dl"), Arc::new(MemorySecrets::default())))
        .await
        .unwrap()
}

/// d: a Grabber package is never announced, however complete it looks; confirming it
/// announces it once, in the Downloads list.
#[tokio::test]
async fn a_finished_link_moved_into_a_grabber_package_is_announced_only_when_confirmed() {
    let data = TempDir::new().unwrap();
    let folder = data.path().join("dl").display().to_string();
    let server = TestServer::start().await;
    let url = server.add_file("/d.bin", pattern_bytes(3_000, 1), Behaviour::default());
    let engine = engine_on(
        &data,
        vec![
            PackageInfo { save_to: folder.clone(), ..stored_package(1, ListKind::Downloads, &[1]) },
            PackageInfo { save_to: folder, ..stored_package(2, ListKind::Grabber, &[2]) },
        ],
        vec![
            LinkInfo { url, name: "d.bin".into(), ..stored_link(1, 1) },
            // Disabled, so the Grabber package is "complete" once a finished link joins it.
            LinkInfo { enabled: false, ..stored_link(2, 2) },
        ],
    )
    .await;
    let mut rx = engine.subscribe();
    engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await, ["p1"]);

    let finished = Selection { packages: vec![], links: vec![LinkId(1)] };
    engine.move_items(finished, MoveTarget::IntoPackage { package: PackageId(2), index: 0 }).await;
    let snap = engine.snapshot().await;
    assert_eq!(snap.packages.len(), 1, "the emptied package is gone");
    assert_eq!(snap.packages[0].list, ListKind::Grabber);
    assert_eq!(link_names(&snap, PackageId(2)), ["d.bin", "2.bin"]);
    assert_eq!(finished_names_so_far(&mut rx), [""; 0], "a Grabber package is not announced");

    engine.confirm(Selection { packages: vec![PackageId(2)], links: vec![] }).await.unwrap();
    assert_eq!(engine.snapshot().await.packages[0].list, ListKind::Downloads);
    assert_eq!(finished_names_so_far(&mut rx), ["p2"]);
    // Nothing is left to confirm, and nothing more to announce.
    engine.confirm(Selection::default()).await.unwrap();
    engine.set_priority(Selection { packages: vec![PackageId(2)], links: vec![] }, Priority::Higher).await;
    assert_eq!(finished_names_so_far(&mut rx), [""; 0]);
    engine.shutdown().await;
}

/// d: a Grabber package that is already complete is announced by its confirmation.
#[tokio::test]
async fn confirming_a_complete_grabber_package_announces_it_once() {
    let data = TempDir::new().unwrap();
    let engine = engine_on(
        &data,
        vec![stored_package(1, ListKind::Grabber, &[1, 2])],
        vec![
            LinkInfo { state: LinkState::Finished, ..stored_link(1, 1) },
            LinkInfo { state: LinkState::Skipped { reason: "there".into() }, ..stored_link(2, 1) },
        ],
    )
    .await;
    let mut rx = engine.subscribe();
    engine.confirm(Selection::default()).await.unwrap();
    assert_eq!(finished_names_so_far(&mut rx), ["p1"]);
    engine.confirm(Selection::default()).await.unwrap();
    assert_eq!(finished_names_so_far(&mut rx), [""; 0]);
    engine.shutdown().await;
}

/// A secret store whose `set` waits until the test opens it. While the engine is inside
/// it the engine reads no further message, so the test decides what is already waiting
/// in the engine's mailbox when it carries on.
#[derive(Default)]
struct GatedSecrets {
    inner: MemorySecrets,
    open: std::sync::Mutex<bool>,
    opened: std::sync::Condvar,
}

impl GatedSecrets {
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

impl SecretStore for GatedSecrets {
    fn read(&self, key: &str) -> ferrofetch_core::storage::Result<Option<String>> {
        self.inner.read(key)
    }

    fn set(&self, key: &str, password: &str) -> ferrofetch_core::storage::Result<()> {
        // Bounded, so a failed test cannot leave the blocking thread waiting for good.
        let closed = self.open.lock().unwrap();
        drop(self.opened.wait_timeout_while(closed, WAIT, |open| !*open).unwrap());
        self.inner.set(key, password)
    }

    fn delete(&self, key: &str) -> ferrofetch_core::storage::Result<()> {
        self.inner.delete(key)
    }
}

/// e: a link is disabled while its transfer runs, which completes and announces the
/// package; the transfer then still reports that it finished (it was past the point
/// where a cancel stops it). That report is about a disabled link: no second notice.
#[tokio::test]
async fn a_link_disabled_while_running_that_still_finishes_does_not_announce_again() {
    let data = TempDir::new().unwrap();
    let downloads = data.path().join("downloads");
    let gate = Arc::new(GatedSecrets::default());
    let mut cfg = config(&data.path().join("engine"), &downloads, Arc::new(MemorySecrets::default()));
    cfg.secrets = gate.clone();
    let engine = Engine::open(cfg).await.unwrap();
    let rx = engine.subscribe();
    let secrets = Arc::new(MemorySecrets::default());
    let mut h = Harness { engine, rx, server: TestServer::start().await, secrets, data, downloads };
    h.settings(|s| {
        s.general.max_chunks = 1;
        s.general.max_downloads = 2;
    })
    .await;
    let quick = h.file("/quick.bin", 3_000, 1, None);
    let slow = h.file("/slow.bin", 60_000, 2, Some(40_000));
    let (_, l) = h.add("pk", &[quick, slow]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    h.until("quick finished, slow loading", |s| {
        state_of(s, l[0].id) == LinkState::Finished && link_in(s, l[1].id).bytes_loaded > 0
    })
    .await;
    // The engine waits inside the login change, with the disable queued behind it, until
    // slow's file is complete. The transfer's report is then queued behind the disable.
    let slow_file = h.target("slow.bin");
    let (login, (), ()) = tokio::join!(
        h.engine.set_login("example.invalid".into(), "user".into(), "password".into()),
        h.engine.set_enabled(links(&[&l[1]]), false),
        async {
            until_exists(&slow_file).await;
            gate.open();
        },
    );
    login.unwrap();
    // The disable answers only after the transfer has ended; its report is handled once
    // the link shows what it said.
    let snap = h.until("slow's report", |s| state_of(s, l[1].id) == LinkState::Finished).await;
    assert!(!link_in(&snap, l[1].id).enabled);
    assert_eq!(finished_names_so_far(&mut rx), ["pk"]);
}

/// e: a disabled link that finishes (started by force) adds no enabled finished file,
/// so the package it belongs to is not announced again.
#[tokio::test]
async fn a_disabled_link_finishing_does_not_announce_again() {
    let mut h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    let (_, l) = h.add("pk", &list).await;
    h.engine.set_enabled(links(&[&l[1]]), false).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await, ["pk"]);
    h.engine.force_start(links(&[&l[1]])).await;
    h.until("b finished", |s| state_of(s, l[1].id) == LinkState::Finished).await;
    assert_eq!(finished_names_so_far(&mut rx), [""; 0]);
}

/// f: enabling a finished link puts a new finished file among the enabled ones, so an
/// already announced package is announced again, once.
#[tokio::test]
async fn enabling_a_finished_link_announces_the_package_again_once() {
    let h = harness().await;
    let list = urls(&h, &["a.bin", "b.bin"], 3_000, None);
    let (_, l) = h.add("pk", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await, ["pk"]);
    h.engine.set_enabled(links(&[&l[1]]), false).await;
    assert_eq!(finished_names_so_far(&mut rx), [""; 0], "the same files minus one: nothing new");
    h.engine.set_enabled(links(&[&l[1]]), true).await;
    assert_eq!(finished_names_so_far(&mut rx), ["pk"]);
    // Enabling what is enabled brings nothing new.
    h.engine.set_enabled(links(&[&l[1]]), true).await;
    assert_eq!(finished_names_so_far(&mut rx), [""; 0]);
}

/// g: one Remove command taking several blocking links away is one announcement.
#[tokio::test]
async fn removing_several_blocking_links_at_once_announces_once() {
    let h = harness().await;
    let good = h.file("/ok.bin", 3_000, 1, None);
    // There when checked (so they reach Downloads), gone when downloaded.
    let missing = |n: u8| h.file(&format!("/missing-{n}.bin"), 1_000, n, None);
    let (_, l) = h.add("pk", &[missing(1), good, missing(2)]).await;
    h.server.remove("/missing-1.bin");
    h.server.remove("/missing-2.bin");
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    assert_eq!(finished_names_until_stopped(&mut rx).await, [""; 0]);
    h.engine.remove(links(&[&l[0], &l[2]]), RemoveMode::ListOnly).await;
    assert_eq!(finished_names_so_far(&mut rx), ["pk"]);
    assert_eq!(h.engine.snapshot().await.links.len(), 1);
}

// ---------------------------------------------------------------- host plugins in the queue

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use base64::Engine as _;
use ferrofetch_core::plugins::{
    CheckResult, DirectHttp, DownloadTarget, HostPlugin, HostRules, PluginContext, PluginError,
    Resolved,
};
use url::Url;

/// One scripted answer of `ScriptPlugin::resolve`.
#[derive(Clone)]
enum Step {
    Answer(Resolved),
    Fail(PluginError),
    /// Never answers: only a cancel ends the call.
    Hang,
}

/// Handles links whose path starts with `/s/`. Each call to `resolve` takes the next
/// step scripted for the link's path; with none left it answers `Ready` with the link
/// itself. Every call is recorded with the answer it was given.
struct ScriptPlugin {
    script: Mutex<HashMap<String, VecDeque<Step>>>,
    calls: Mutex<Vec<(String, Option<String>)>>,
    rules: HostRules,
}

const SCRIPTED_PREFIX: &str = "/s/";

impl ScriptPlugin {
    fn new(rules: HostRules) -> Arc<ScriptPlugin> {
        Arc::new(ScriptPlugin { script: Mutex::default(), calls: Mutex::default(), rules })
    }
    fn script(&self, path: &str, steps: Vec<Step>) {
        self.script.lock().unwrap().insert(path.to_string(), steps.into());
    }
    fn calls(&self, path: &str) -> Vec<Option<String>> {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|(p, _)| p == path).map(|(_, a)| a.clone()).collect()
    }
}

#[async_trait]
impl HostPlugin for ScriptPlugin {
    fn id(&self) -> &'static str {
        "scripted"
    }
    fn handles(&self, url: &Url) -> bool {
        url.path().starts_with(SCRIPTED_PREFIX)
    }
    fn rules(&self, _host: &str) -> HostRules {
        self.rules.clone()
    }
    async fn crawl(&self, _cx: &PluginContext, _url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(Vec::new())
    }
    async fn check(&self, _cx: &PluginContext, _url: &Url) -> Result<CheckResult, PluginError> {
        Err(PluginError::Failed("not scripted".into()))
    }
    async fn resolve(
        &self,
        _cx: &PluginContext,
        url: &Url,
        answer: Option<String>,
    ) -> Result<Resolved, PluginError> {
        self.calls.lock().unwrap().push((url.path().to_string(), answer));
        let step = self.script.lock().unwrap().get_mut(url.path()).and_then(|s| s.pop_front());
        match step {
            Some(Step::Answer(r)) => Ok(r),
            Some(Step::Fail(e)) => Err(e),
            Some(Step::Hang) => std::future::pending().await,
            None => Ok(Resolved::Ready(DownloadTarget {
                url: url.clone(),
                headers: vec![],
                cookies: vec![],
            })),
        }
    }
}

/// The scripted plugin first, then plain HTTP for everything else.
async fn plugin_harness(plugin: &Arc<ScriptPlugin>) -> Harness {
    let plugins: Vec<Arc<dyn HostPlugin>> = vec![plugin.clone(), Arc::new(DirectHttp)];
    harness_full(TEST_RETRY_MS, Registry::with(plugins)).await
}

/// Every state the event stream announces for `id`, in order, without repeats in a row,
/// until `stop` holds for one of them.
async fn states_until(
    rx: &mut Receiver<EngineEvent>,
    id: LinkId,
    stop: impl Fn(&LinkState) -> bool,
) -> Vec<LinkState> {
    let mut seen: Vec<LinkState> = Vec::new();
    wait_for(rx, |e| {
        let EngineEvent::LinksUpserted(ls) = e else { return false };
        for l in ls.iter().filter(|l| l.id == id) {
            if seen.last() != Some(&l.state) {
                seen.push(l.state.clone());
            }
        }
        seen.last().is_some_and(&stop)
    })
    .await;
    seen
}

#[tokio::test]
async fn waiting_counts_down_then_downloads() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    h.settings(|s| s.general.max_downloads = 1).await;
    plugin.script("/s/w.bin", vec![Step::Answer(Resolved::Wait { seconds: 3 })]);
    let w = h.file("/s/w.bin", 5_000, 1, None);
    let other = h.file("/other.bin", 5_000, 2, None);
    let (_, l) = h.add("p", &[w, other]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let seen = states_until(&mut rx, l[0].id, |s| *s == LinkState::Finished).await;
    // The 1 s countdown ticks at a phase of its own (and Windows timers are coarse), so
    // which whole seconds get shown varies; what holds is: 3 first, then falling, with
    // at least one tick shown before the wait is over.
    let shown: Vec<u32> = seen
        .iter()
        .filter_map(|s| match s {
            LinkState::Waiting { seconds_left } => Some(*seconds_left),
            _ => None,
        })
        .collect();
    assert_eq!(shown[0], 3, "{seen:?}");
    assert!(shown.len() >= 2, "{seen:?}");
    assert!(shown.windows(2).all(|w| w[0] > w[1]), "{seen:?}");
    assert_eq!(seen.last(), Some(&LinkState::Finished));
    assert_eq!(seen[seen.len() - 2], LinkState::Downloading, "{seen:?}");
    // The waiting link held no slot: with one slot, the other link ran during the wait.
    let snap = h.until("both finished", all_finished).await;
    let other_done = link_in(&snap, l[1].id).finished_at.unwrap();
    let wait_done = link_in(&snap, l[0].id).finished_at.unwrap();
    assert!(other_done <= wait_done);
    assert_eq!(plugin.calls("/s/w.bin"), [None, None], "resolved again after the wait");
    assert_eq!(std::fs::read(h.target("w.bin")).unwrap(), pattern_bytes(5_000, 1));
    assert_eq!(h.server.hits("/s/w.bin"), 1, "nothing fetched before the wait was over");
}

#[tokio::test]
async fn waiting_link_frees_its_slot_for_the_other_link_at_once() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    h.settings(|s| s.general.max_downloads = 1).await;
    plugin.script("/s/w.bin", vec![Step::Answer(Resolved::Wait { seconds: 30 })]);
    let w = h.file("/s/w.bin", 5_000, 1, None);
    let other = h.file("/other.bin", 5_000, 2, None);
    let (_, l) = h.add("p", &[w, other]).await;
    h.engine.start().await;
    let snap = h
        .until("other finished while waiting", |s| state_of(s, l[1].id) == LinkState::Finished)
        .await;
    assert!(matches!(state_of(&snap, l[0].id), LinkState::Waiting { seconds_left } if seconds_left > 20));
    // Stopping the waiting link ends the wait; nothing is fetched.
    h.engine.stop_items(links(&[&l[0]])).await;
    let snap = h.until("engine stopped", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Stopped);
    assert_eq!(h.server.hits("/s/w.bin"), 0);
}

fn plugin_prompt(e: &EngineEvent) -> Option<(u64, String)> {
    match e {
        EngineEvent::Prompt(UserPrompt { id, kind: PromptKind::Plugin { text } }) => {
            Some((*id, text.clone()))
        }
        _ => None,
    }
}

#[tokio::test]
async fn ask_prompts_then_downloads_with_answer() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    h.settings(|s| s.general.max_downloads = 1).await;
    plugin.script("/s/a.bin", vec![Step::Answer(Resolved::Ask { text: "Password?".into() })]);
    let a = h.file("/s/a.bin", 6_000, 3, None);
    let other = h.file("/other.bin", 5_000, 4, None);
    let (_, l) = h.add("p", &[a, other]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let prompt = wait_for(&mut rx, |e| plugin_prompt(e).is_some()).await;
    let (id, text) = plugin_prompt(&prompt).unwrap();
    assert_eq!(text, "Password?");
    // While the question is open the link holds no slot: the other link runs and finishes.
    let snap = h.until("other finished", |s| state_of(s, l[1].id) == LinkState::Finished).await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::NeedsInput { prompt_id: id });
    assert_eq!(snap.run_state, RunState::Running, "an open question keeps the run going");
    assert_eq!(h.server.hits("/s/a.bin"), 0);
    assert_eq!(
        snap.prompts,
        vec![UserPrompt { id, kind: PromptKind::Plugin { text: "Password?".into() } }],
        "the snapshot carries the open plugin question"
    );

    h.engine.answer_prompt(id, PromptAnswer::Text("secret".into())).await;
    wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(id)).await;
    let snap = h.until("asked link finished", all_finished).await;
    assert!(snap.prompts.is_empty());
    assert_eq!(state_of(&snap, l[0].id), LinkState::Finished);
    assert_eq!(plugin.calls("/s/a.bin"), [None, Some("secret".to_string())]);
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), pattern_bytes(6_000, 3));
}

#[tokio::test]
async fn cancelled_ask_ends_stopped() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/c.bin", vec![Step::Answer(Resolved::Ask { text: "Code?".into() })]);
    let c = h.file("/s/c.bin", 5_000, 5, None);
    let (_, l) = h.add("p", &[c]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let prompt = wait_for(&mut rx, |e| plugin_prompt(e).is_some()).await;
    let (id, _) = plugin_prompt(&prompt).unwrap();
    h.engine.answer_prompt(id, PromptAnswer::Cancel).await;
    wait_for(&mut rx, |e| *e == EngineEvent::PromptClosed(id)).await;
    let snap = h.until("engine stopped", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Stopped);
    assert_eq!(plugin.calls("/s/c.bin"), [None], "not resolved again");
    assert_eq!(h.server.hits("/s/c.bin"), 0);
}

#[tokio::test]
async fn plugin_prompt_closes_when_link_is_stopped_reset_or_removed() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    let ask = || Step::Answer(Resolved::Ask { text: "?".into() });
    for n in ["x", "y", "z"] {
        // The reset link asks a second time; a third question is never reached.
        plugin.script(&format!("/s/{n}.bin"), vec![ask(), ask()]);
    }
    let list: Vec<String> =
        ["x", "y", "z"].iter().map(|n| h.file(&format!("/s/{n}.bin"), 1_000, 1, None)).collect();
    let (_, l) = h.add("p", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut asked: HashMap<LinkId, u64> = HashMap::new();
    h.until("all three asked", |s| {
        s.links.iter().all(|l| matches!(l.state, LinkState::NeedsInput { .. }))
    })
    .await;
    for link in h.engine.snapshot().await.links {
        if let LinkState::NeedsInput { prompt_id } = link.state {
            asked.insert(link.id, prompt_id);
        }
    }
    h.engine.stop_items(links(&[&l[0]])).await;
    h.engine.reset(links(&[&l[1]])).await;
    h.engine.remove(links(&[&l[2]]), RemoveMode::ListOnly).await;
    let mut closed = Vec::new();
    wait_for(&mut rx, |e| {
        if let EngineEvent::PromptClosed(id) = e {
            closed.push(*id);
        }
        closed.len() == 3
    })
    .await;
    closed.sort();
    let mut expected: Vec<u64> = asked.values().copied().collect();
    expected.sort();
    assert_eq!(closed, expected);
    let snap = h.until("reset link asks again", |s| {
        matches!(state_of(s, l[1].id), LinkState::NeedsInput { prompt_id } if prompt_id != asked[&l[1].id])
    })
    .await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Stopped);
    assert!(snap.links.iter().all(|x| x.id != l[2].id));
    // Answering a withdrawn question does nothing.
    h.engine.answer_prompt(asked[&l[0].id], PromptAnswer::Text("late".into())).await;
    assert_eq!(state_of(&h.engine.snapshot().await, l[0].id), LinkState::Stopped);
    assert_eq!(plugin.calls("/s/x.bin"), [None]);
}

#[tokio::test]
async fn ready_target_with_other_url_and_header_is_what_gets_downloaded() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    // The real file demands a login, which only the plugin's header carries.
    let b = Behaviour { basic_auth: Some(("u".into(), "p".into())), ..Behaviour::default() };
    let real = h.server.add_file("/real/file.bin", pattern_bytes(9_000, 6), b);
    let auth = base64::engine::general_purpose::STANDARD.encode("u:p");
    let target = DownloadTarget {
        url: Url::parse(&real).unwrap(),
        headers: vec![("Authorization".into(), format!("Basic {auth}"))],
        cookies: vec![("session".into(), "abc".into()), ("lang".into(), "en".into())],
    };
    plugin.script("/s/page", vec![Step::Answer(Resolved::Ready(target))]);
    // The link itself points nowhere the server knows.
    let link = format!("http://127.0.0.1:{}/s/page", h.server.port());
    let (_, l) = h.add("p", &[link]).await;
    h.engine.start().await;
    let snap = h.until("finished", all_finished).await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Finished);
    assert_eq!(std::fs::read(h.target("page")).unwrap(), pattern_bytes(9_000, 6));
    assert_eq!(h.server.hits("/s/page"), 0);
    assert!(h.server.hits("/real/file.bin") >= 1);
}

#[tokio::test]
async fn plugin_error_with_retryable_status_waits_then_succeeds() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let h = plugin_harness(&plugin).await;
    plugin.script("/s/r.bin", vec![Step::Fail(PluginError::Http(503))]);
    let r = h.file("/s/r.bin", 4_000, 7, None);
    let (_, l) = h.add("p", &[r]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let seen = states_until(&mut rx, l[0].id, |s| *s == LinkState::Finished).await;
    assert!(seen.iter().any(|s| matches!(s, LinkState::Waiting { .. })), "{seen:?}");
    assert_eq!(plugin.calls("/s/r.bin").len(), 2);
    assert_eq!(std::fs::read(h.target("r.bin")).unwrap(), pattern_bytes(4_000, 7));
}

#[tokio::test]
async fn plugin_failure_fails_the_link_with_its_text() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/f.bin", vec![Step::Fail(PluginError::Failed("The host removed this file".into()))]);
    plugin.script("/s/g.bin", vec![Step::Fail(PluginError::Http(403))]);
    let f = h.file("/s/f.bin", 1_000, 1, None);
    let g = h.file("/s/g.bin", 1_000, 2, None);
    let (_, l) = h.add("p", &[f, g]).await;
    h.engine.start().await;
    let snap = h.until("engine stopped", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(
        state_of(&snap, l[0].id),
        LinkState::Failed { reason: "The host removed this file".into() }
    );
    assert_eq!(state_of(&snap, l[1].id), LinkState::Failed { reason: "Server answered HTTP 403".into() });
    assert_eq!(plugin.calls("/s/g.bin").len(), 1, "a 403 is not retried");
}

/// Closes the harness's engine, writes one Downloads package holding `url` into its
/// list, and opens the engine again with `registry`. Returns the saved link.
async fn saved_download(h: &mut Harness, url: &str, registry: Registry) -> LinkInfo {
    h.engine.shutdown().await;
    let dir = h.data.path().join("engine");
    let name = url.rsplit('/').next().unwrap_or_default().to_string();
    let link = LinkInfo { url: url.to_string(), name, ..stored_link(1, 1) };
    let package = PackageInfo {
        save_to: h.downloads.display().to_string(),
        ..stored_package(1, ListKind::Downloads, &[1])
    };
    let store = Store::open(&dir).unwrap();
    let changes = ChangeSet {
        upsert_links: vec![link.clone()],
        upsert_packages: vec![(package, 0)],
        ..ChangeSet::default()
    };
    store.save_batch(&changes).unwrap();
    drop(store);
    let mut cfg = config(&dir, &h.downloads, h.secrets.clone());
    cfg.retry_scale_ms = Some(TEST_RETRY_MS);
    cfg.registry = Arc::new(registry);
    h.engine = Engine::open(cfg).await.unwrap();
    h.rx = h.engine.subscribe();
    link
}

#[tokio::test]
async fn link_no_plugin_handles_fails_with_reason() {
    // Only the scripted plugin: a plain link has no plugin, as an ftp link would not.
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = harness_full(TEST_RETRY_MS, Registry::with(vec![plugin.clone()])).await;
    let plain = h.file("/plain.bin", 1_000, 1, None);
    // The grabber never moves a link no plugin handles to Downloads (it stays there as
    // unsupported, see tests/grabber.rs). One saved in Downloads earlier, by a version
    // that had a plugin for it, is what reaches the scheduler; so that list is written
    // directly and the engine opened on it.
    let l = [saved_download(&mut h, &plain, Registry::with(vec![plugin.clone()])).await];
    h.engine.start().await;
    let snap = h.until("engine stopped", |s| s.run_state == RunState::Stopped).await;
    let LinkState::Failed { reason } = state_of(&snap, l[0].id) else {
        panic!("expected a failure: {:?}", states(&snap))
    };
    assert!(reason.contains("not supported"), "{reason}");
    assert_eq!(h.server.hits("/plain.bin"), 0);
}

#[tokio::test]
async fn stop_and_shutdown_while_resolving_end_the_call() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/hang.bin", vec![Step::Hang, Step::Hang]);
    let u = h.file("/s/hang.bin", 1_000, 1, None);
    let (_, l) = h.add("p", &[u]).await;
    h.engine.start().await;
    h.until("resolving", |_| plugin.calls("/s/hang.bin").len() == 1).await;
    tokio::time::timeout(WAIT, h.engine.stop()).await.expect("stop returns while resolving");
    let snap = h.engine.snapshot().await;
    assert_eq!(state_of(&snap, l[0].id), LinkState::Queued);
    h.engine.start().await;
    h.until("resolving again", |_| plugin.calls("/s/hang.bin").len() == 2).await;
    tokio::time::timeout(WAIT, h.engine.shutdown()).await.expect("shutdown returns while resolving");
}

#[tokio::test]
async fn host_rule_max_downloads_caps_the_host() {
    let rules = HostRules { max_downloads: Some(1), ..HostRules::default() };
    let plugin = ScriptPlugin::new(rules);
    let h = plugin_harness(&plugin).await;
    h.settings(|s| {
        s.general.max_downloads = 4;
        s.general.max_per_host = 2;
    })
    .await;
    let list: Vec<String> = (0..3)
        .map(|i| h.file(&format!("/s/{i}.bin"), 20_000, i as u8, Some(60_000)))
        .collect();
    h.add("p", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut seen = HashMap::new();
    let mut most = 0;
    wait_for(&mut rx, |e| {
        track(&mut seen, e);
        most = most.max(seen.values().filter(|s| **s == LinkState::Downloading).count());
        matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))
    })
    .await;
    assert_eq!(most, 1);
    assert_eq!(h.server.max_parallel_total(), 1);
    assert!(all_finished(&h.engine.snapshot().await));

    // Control: plain links on the same host, under no plugin rule, use both host slots.
    let list: Vec<String> = (0..3)
        .map(|i| h.file(&format!("/plain/p{i}.bin"), 20_000, i as u8, Some(60_000)))
        .collect();
    h.add("plain", &list).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    wait_for(&mut rx, |e| matches!(e, EngineEvent::RunStateChanged(RunState::Stopped))).await;
    assert_eq!(h.server.max_parallel_total(), 2);
}

/// Downloads one 4 MiB file with four connections allowed and returns the most
/// connections the server saw at once.
async fn connections_used(rules: HostRules, scripted: bool) -> u32 {
    const LEN: usize = 4 * 1024 * 1024;
    let plugin = ScriptPlugin::new(rules);
    let mut h = plugin_harness(&plugin).await;
    h.settings(|s| s.general.max_chunks = 4).await;
    let path = if scripted { "/s/big.bin" } else { "/big.bin" };
    let u = h.file(path, LEN, 8, Some(4_000_000));
    h.add("p", &[u]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("big.bin")).unwrap(), pattern_bytes(LEN, 8));
    h.server.max_parallel(path)
}

#[tokio::test]
async fn host_rule_max_chunks_gives_one_connection() {
    let one = HostRules { max_chunks: Some(1), ..HostRules::default() };
    assert_eq!(connections_used(one, true).await, 1);
    // Control: without the rule the same file uses several connections.
    assert!(connections_used(HostRules::default(), true).await > 1);
}

#[tokio::test]
async fn host_rule_not_resumable_gives_one_connection() {
    let rules = HostRules { resumable: Some(false), ..HostRules::default() };
    assert_eq!(connections_used(rules, true).await, 1);
    // The plain link on the same server is not under the scripted plugin's rules.
    assert!(connections_used(HostRules::default(), false).await > 1);
}

// ---------------------------------------------------------------- a host answer belongs to the link

fn ask(text: &str) -> Step {
    Step::Answer(Resolved::Ask { text: text.into() })
}

/// Starts the engine, waits for the plugin's question and answers it with `answer`.
async fn answer_first_prompt(rx: &mut Receiver<EngineEvent>, h: &Harness, answer: &str) -> u64 {
    let prompt = wait_for(rx, |e| plugin_prompt(e).is_some()).await;
    let (id, _) = plugin_prompt(&prompt).unwrap();
    h.engine.answer_prompt(id, PromptAnswer::Text(answer.into())).await;
    id
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

#[tokio::test]
async fn answer_is_kept_through_a_host_wait() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/a.bin", vec![ask("Password?"), Step::Answer(Resolved::Wait { seconds: 1 })]);
    let u = h.file("/s/a.bin", 3_000, 1, None);
    h.add("p", &[u]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    answer_first_prompt(&mut rx, &h, "pw").await;
    h.until("finished", all_finished).await;
    assert_eq!(plugin.calls("/s/a.bin"), [None, some("pw"), some("pw")]);
}

#[tokio::test]
async fn answer_is_kept_through_a_retryable_download_error() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/a.bin", vec![ask("Password?")]);
    let b = Behaviour { fail_first: 1, ..Behaviour::default() };
    let u = h.server.add_file("/s/a.bin", pattern_bytes(3_000, 2), b);
    h.add("p", &[u]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    answer_first_prompt(&mut rx, &h, "pw").await;
    h.until("finished", all_finished).await;
    assert_eq!(h.server.hits("/s/a.bin"), 2, "the first GET got a 503, the retry the file");
    assert_eq!(plugin.calls("/s/a.bin"), [None, some("pw"), some("pw")]);
}

#[tokio::test]
async fn answer_is_kept_through_a_global_stop() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/a.bin", vec![ask("Password?"), Step::Hang]);
    let u = h.file("/s/a.bin", 3_000, 3, None);
    h.add("p", &[u]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    answer_first_prompt(&mut rx, &h, "pw").await;
    h.until("resolving with the answer", |_| plugin.calls("/s/a.bin").len() == 2).await;
    h.engine.stop().await;
    h.engine.start().await;
    // The stop's own `Stopped` comes first; the run after the restart ends with the next.
    let (mut prompts, mut restarted) = (0, false);
    wait_for(&mut rx, |e| {
        prompts += usize::from(plugin_prompt(e).is_some());
        restarted |= *e == EngineEvent::RunStateChanged(RunState::Running);
        restarted && *e == EngineEvent::RunStateChanged(RunState::Stopped)
    })
    .await;
    assert!(all_finished(&h.engine.snapshot().await));
    assert_eq!(prompts, 0, "no second question");
    assert_eq!(plugin.calls("/s/a.bin"), [None, some("pw"), some("pw")]);
}

#[tokio::test]
async fn asking_again_replaces_the_answer() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    let wait = Step::Answer(Resolved::Wait { seconds: 1 });
    plugin.script("/s/a.bin", vec![ask("Password?"), ask("Wrong, again?"), wait]);
    let u = h.file("/s/a.bin", 3_000, 4, None);
    h.add("p", &[u]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let first = answer_first_prompt(&mut rx, &h, "wrong").await;
    let prompt = wait_for(&mut rx, |e| plugin_prompt(e).is_some()).await;
    let (second, text) = plugin_prompt(&prompt).unwrap();
    assert_ne!(second, first);
    assert_eq!(text, "Wrong, again?");
    h.engine.answer_prompt(second, PromptAnswer::Text("right".into())).await;
    h.until("finished", all_finished).await;
    assert_eq!(plugin.calls("/s/a.bin"), [None, some("wrong"), some("right"), some("right")]);
}

#[tokio::test]
async fn finished_then_reset_asks_from_scratch() {
    let plugin = ScriptPlugin::new(HostRules::default());
    let mut h = plugin_harness(&plugin).await;
    plugin.script("/s/a.bin", vec![ask("Password?")]);
    let u = h.file("/s/a.bin", 3_000, 5, None);
    let (_, l) = h.add("p", &[u]).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    answer_first_prompt(&mut rx, &h, "pw").await;
    h.until("finished", |s| all_finished(s) && s.run_state == RunState::Stopped).await;
    h.engine.reset(links(&[&l[0]])).await;
    h.engine.start().await;
    h.until("finished again", |s| all_finished(s) && s.run_state == RunState::Stopped).await;
    assert_eq!(plugin.calls("/s/a.bin"), [None, some("pw"), None]);
}
