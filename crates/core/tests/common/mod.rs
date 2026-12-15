//! The engine harness shared by the newer test files: a temp data folder, in-memory
//! secrets and the local test server. Every wait is on events or observable state.
// Each test file uses its own part of this.
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::{MemorySecrets, SecretStore};
use ferrofetch_shared::{
    AddLinksRequest, EngineEvent, LinkId, LinkInfo, LinkState, ListKind, Notice, PackageId,
    PackageInfo, Priority, Selection, Settings, Snapshot,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tempfile::TempDir;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

/// Longest any single wait may take before the test fails.
pub const WAIT: Duration = Duration::from_secs(15);
/// Retry waits start at this many milliseconds in tests.
pub const TEST_RETRY_MS: u64 = 10;

pub struct Harness {
    pub engine: Engine,
    pub rx: Receiver<EngineEvent>,
    pub server: TestServer,
    pub secrets: Arc<dyn SecretStore>,
    pub data: TempDir,
    pub downloads: PathBuf,
}

pub fn config(data: &Path, downloads: &Path, secrets: Arc<dyn SecretStore>) -> EngineConfig {
    EngineConfig {
        data_dir: data.to_path_buf(),
        default_download_dir: downloads.to_path_buf(),
        secrets,
        retry_scale_ms: Some(TEST_RETRY_MS),
        registry: Arc::new(builtin_registry()),
    }
}

/// The built-in plugins, finding no program on the PATH: what a test sees never depends
/// on what this machine has installed (ffmpeg, say).
pub fn builtin_registry() -> Registry {
    Registry::with_builtin_search_path(OsString::new())
}

/// A fresh engine with single-connection transfers and links that go straight to the
/// Downloads list.
pub async fn harness() -> Harness {
    harness_with_secrets(Arc::new(MemorySecrets::default())).await
}

pub async fn harness_with_secrets(secrets: Arc<dyn SecretStore>) -> Harness {
    harness_full(secrets, builtin_registry()).await
}

/// Like `harness`, with `registry`'s plugins instead of the built-in ones.
pub async fn harness_with_registry(registry: Registry) -> Harness {
    harness_full(Arc::new(MemorySecrets::default()), registry).await
}

pub async fn harness_full(secrets: Arc<dyn SecretStore>, registry: Registry) -> Harness {
    let data = TempDir::new().unwrap();
    let downloads = data.path().join("downloads");
    let mut cfg = config(&data.path().join("engine"), &downloads, secrets.clone());
    cfg.registry = Arc::new(registry);
    let engine = Engine::open(cfg).await.unwrap();
    let rx = engine.subscribe();
    let h = Harness { engine, rx, server: TestServer::start().await, secrets, data, downloads };
    h.settings(|s| {
        s.general.max_chunks = 1;
        s.grabber.auto_add = true;
    })
    .await;
    h
}

impl Harness {
    pub async fn settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.engine.snapshot().await.settings;
        f(&mut s);
        self.engine.update_settings(s).await.unwrap();
    }

    pub fn file(&self, path: &str, len: usize, seed: u8, bps: Option<u64>) -> String {
        let b = Behaviour { throttle_bps: bps, ..Behaviour::default() };
        self.server.add_file(path, pattern_bytes(len, seed), b)
    }

    /// Adds the URLs as one package and returns it with its links in list order.
    pub async fn add(&self, package: &str, urls: &[String]) -> (PackageInfo, Vec<LinkInfo>) {
        self.add_request(request(package, urls)).await
    }

    /// Sends `req` (which must name its package) and returns the package once every
    /// link of it is in the Downloads list.
    pub async fn add_request(&self, req: AddLinksRequest) -> (PackageInfo, Vec<LinkInfo>) {
        let package = req.package_name.clone().expect("the request names its package");
        let wanted: Vec<String> =
            req.text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let mut rx = self.engine.subscribe();
        self.engine.add_links(req).await.unwrap();
        let snap = until_on(&self.engine, &mut rx, "the added links in Downloads", |s| {
            wanted.iter().all(|url| {
                s.links.iter().any(|l| {
                    &l.url == url
                        && s.packages.iter().any(|p| p.id == l.package_id && p.list == ListKind::Downloads)
                })
            })
        })
        .await;
        let p = snap.packages.iter().rev().find(|p| p.name == package).unwrap().clone();
        let links = p.links.iter().map(|id| link_in(&snap, *id).clone()).collect();
        (p, links)
    }

    /// Returns the first snapshot for which `f` holds, re-checking after every event.
    pub async fn until(&mut self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
        until_on(&self.engine, &mut self.rx, what, f).await
    }

    pub fn target(&self, name: &str) -> PathBuf {
        self.downloads.join(name)
    }

    /// Opens the same data folder again (after a shutdown or a simulated kill).
    pub async fn reopen(&self) -> Engine {
        let dir = self.data.path().join("engine");
        Engine::open(config(&dir, &self.downloads, self.secrets.clone())).await.unwrap()
    }
}

/// A plain request for `urls` as the package `package`.
pub fn request(package: &str, urls: &[String]) -> AddLinksRequest {
    AddLinksRequest {
        text: urls.join("\n"),
        save_to: None,
        package_name: Some(package.to_string()),
        archive_password: None,
        priority: Priority::Default,
        auto_extract: None,
        auto_start: false,
    }
}

pub async fn until_on(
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
            Err(_) => panic!("timed out waiting for {what}; states: {:?}; warnings: {:?}", states(&snap), snap.warnings),
        }
    }
}

/// How often `until_polled` looks again.
const POLL: Duration = Duration::from_millis(50);

/// Like `until_on`, for a state whose change sends no event: looks again every `POLL`.
pub async fn until_polled(engine: &Engine, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let snap = engine.snapshot().await;
        if f(&snap) {
            return snap;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}; warnings: {:?}", snap.warnings);
        tokio::time::sleep(POLL).await;
    }
}

/// Next event matching `f`, skipping others; fails after `WAIT`.
pub async fn wait_for(rx: &mut Receiver<EngineEvent>, mut f: impl FnMut(&EngineEvent) -> bool) -> EngineEvent {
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

/// The text of the next warning notice.
pub async fn next_warning(rx: &mut Receiver<EngineEvent>) -> String {
    match wait_for(rx, |e| matches!(e, EngineEvent::Notice(Notice::Warning { .. }))).await {
        EngineEvent::Notice(Notice::Warning { text }) => text,
        _ => unreachable!(),
    }
}

/// Every warning notice already received, without waiting.
pub fn warnings_so_far(rx: &mut Receiver<EngineEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let EngineEvent::Notice(Notice::Warning { text }) = event {
            out.push(text);
        }
    }
    out
}

pub fn link_in(snap: &Snapshot, id: LinkId) -> &LinkInfo {
    snap.links.iter().find(|l| l.id == id).expect("link in snapshot")
}

pub fn state_of(snap: &Snapshot, id: LinkId) -> LinkState {
    link_in(snap, id).state.clone()
}

pub fn states(snap: &Snapshot) -> Vec<(String, LinkState)> {
    snap.links.iter().map(|l| (l.name.clone(), l.state.clone())).collect()
}

pub fn all_finished(snap: &Snapshot) -> bool {
    !snap.links.is_empty() && snap.links.iter().all(|l| l.state == LinkState::Finished)
}

pub fn links(ids: &[&LinkInfo]) -> Selection {
    Selection { packages: vec![], links: ids.iter().map(|l| l.id).collect() }
}

pub fn pkgs(ids: &[&PackageInfo]) -> Selection {
    Selection { packages: ids.iter().map(|p| p.id).collect(), links: vec![] }
}

/// What must survive a restart of a link: everything but live transfer figures and state.
pub fn lasting(l: &LinkInfo) -> (LinkId, PackageId, String, String, bool, Priority, String) {
    (l.id, l.package_id, l.url.clone(), l.name.clone(), l.enabled, l.priority, l.comment.clone())
}

pub fn part(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", target.display()))
}

pub fn part_state(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part.state", target.display()))
}
