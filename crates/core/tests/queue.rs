//! The queue end to end: the `Engine` handle against the local test server, with a temp
//! data folder and in-memory secrets. Every wait is on events or observable state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::storage::{ChangeSet, MemorySecrets, Store};
use ferrofetch_core::TransferState;
use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, ExtractState, FileExistsPolicy, LinkId, LinkInfo,
    LinkPatch, LinkState, ListKind, MoveTarget, Notice, PackageId, PackageInfo, PackagePatch,
    Priority, PromptAnswer, PromptKind, ProxyEntry, ProxyKind, RemoveMode, RunState, Selection,
    Settings, Snapshot, UserPrompt,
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
        until_on(&self.engine, &mut self.rx, what, f).await
    }

    fn target(&self, name: &str) -> PathBuf {
        self.downloads.join(name)
    }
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
    let unknown = h.file("/unknown.bin", 200, 3, None);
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
        availability: Availability::Unknown,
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
    }
}

#[tokio::test]
async fn failed_link_has_reason_and_retry_works() {
    let mut h = harness().await;
    let missing = format!("http://127.0.0.1:{}/later.bin", h.server.port());
    let (_, l) = h.add("pk", &[missing]).await;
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

    h.engine.set_login("127.0.0.1".into(), creds.0.clone(), creds.1.clone()).await;
    let snap = h.engine.snapshot().await;
    assert!(snap.settings.login_hosts.iter().any(|x| x.host == "127.0.0.1" && x.username == "user"));
    let file = std::fs::read_to_string(h.data.path().join("engine").join("settings.json")).unwrap();
    assert!(!file.contains(&creds.1), "the password must not reach the settings file");
    assert!(file.contains("127.0.0.1"));

    h.engine.retry(links(&[&l[0]])).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("private.bin")).unwrap(), pattern_bytes(9_000, 6));

    h.engine.remove_login("127.0.0.1".into()).await;
    assert!(h.engine.snapshot().await.settings.login_hosts.is_empty());
    let _ = &h.secrets;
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
        enabled,
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port,
        username: None,
    };
    let unused = TestServer::start_proxy().await;
    h.settings(|s| {
        s.connection.proxies = vec![
            entry(unused.port(), false),
            entry(closed, true),
            entry(proxy.port(), true),
            entry(unused.port(), true),
        ]
    })
    .await;
    let list = urls(&h, &["a.bin", "b.bin"], 20_000, None);
    h.add("p", &list).await;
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
    let (_, l) = h.add("twice", &[url.clone(), url]).await;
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
    h.engine
        .add_links(AddLinksRequest {
            text: h.file("/q.bin", 1_000, 7, None),
            save_to: Some(other.display().to_string()),
            package_name: Some("q".into()),
            archive_password: None,
            priority: Priority::Default,
            auto_extract: None,
            auto_start: false,
        })
        .await
        .unwrap();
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
