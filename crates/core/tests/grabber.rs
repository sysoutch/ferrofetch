//! The link grabber end to end: pasted links are checked, filtered, packaged and wait in
//! the Grabber list until confirmed; plus the pure packaging rules behind it. Every wait
//! is on events or observable state.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::packaging::{
    apply_packagizer, expand_placeholders, is_filtered, matches, package_name_for, LocalDate,
    Placeholders,
};
use ferrofetch_core::plugins::{
    CheckResult, DownloadTarget, HostPlugin, HostRules, PluginContext, PluginError, Registry,
    Resolved,
};
use ferrofetch_core::storage::{ChangeSet, MemorySecrets, Store};
use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, ExtractState, FilterRule, LinkId, LinkInfo,
    LinkState, ListKind, Notice, PackageId, PackageInfo, PackagizerRule, Priority, RuleActions,
    RuleConditions, RunState, Selection, Settings, Snapshot, TextMatch,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tempfile::TempDir;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;
use url::Url;

// ---------------------------------------------------------------- pure rules

fn info(name: &str, host: &str, size: Option<u64>) -> LinkInfo {
    LinkInfo {
        id: LinkId(1),
        package_id: PackageId(1),
        url: format!("https://{host}/{name}"),
        name: name.into(),
        host: host.into(),
        size,
        state: LinkState::Queued,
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

fn when(f: impl FnOnce(&mut RuleConditions)) -> RuleConditions {
    let mut c = RuleConditions::default();
    f(&mut c);
    c
}

#[test]
fn groups_multipart_archives() {
    for n in ["movie.part1.rar", "movie.part02.rar", "movie.r00", "movie.7z.001", "movie.zip"] {
        assert_eq!(package_name_for(n), "movie", "{n}");
    }
    // The case is the file's own; grouping compares names without it, so the package
    // keeps the case of its first link.
    assert_eq!(package_name_for("Movie.rar"), "Movie");
}

#[test]
fn plain_files_keep_their_stem() {
    assert_eq!(package_name_for("debian-13.iso"), "debian-13");
    assert_eq!(package_name_for("my_holiday.photos.zip"), "my holiday photos");
}

#[test]
fn rule_sets_folder_by_extension() {
    let rules = vec![
        PackagizerRule {
            name: "disabled".into(),
            enabled: false,
            when: RuleConditions::default(),
            then: RuleActions { save_to: Some("D:/never".into()), ..RuleActions::default() },
        },
        PackagizerRule {
            name: "isos".into(),
            enabled: true,
            when: when(|c| c.extensions = vec!["iso".into()]),
            then: RuleActions { save_to: Some("D:/iso/<host>".into()), ..RuleActions::default() },
        },
        PackagizerRule {
            name: "everything".into(),
            enabled: true,
            when: RuleConditions::default(),
            then: RuleActions {
                save_to: Some("D:/other".into()),
                priority: Some(Priority::Higher),
                ..RuleActions::default()
            },
        },
    ];
    let iso = info("debian-13.ISO", "example.org", Some(1));
    let actions = apply_packagizer(&rules, &iso, &iso.url);
    // The first matching enabled rule's folder stands; the later rule fills the priority.
    assert_eq!(actions.save_to.as_deref(), Some("D:/iso/<host>"));
    assert_eq!(actions.priority, Some(Priority::Higher));
    let values = Placeholders {
        host: &iso.host,
        package: "debian-13",
        ext: "ISO",
        date: LocalDate { year: 2026, month: 12, day: 14 },
    };
    assert_eq!(expand_placeholders(actions.save_to.as_deref().unwrap(), &values), "D:/iso/example.org");
    let zip = info("a.zip", "example.org", Some(1));
    assert_eq!(apply_packagizer(&rules, &zip, &zip.url).save_to.as_deref(), Some("D:/other"));
}

#[test]
fn filter_drops_by_size_and_host() {
    let rules = vec![FilterRule {
        name: "small from ads".into(),
        enabled: true,
        when: when(|c| {
            c.host = Some(TextMatch::Contains("ADS.".into()));
            c.max_size = Some(1_000);
        }),
    }];
    assert!(is_filtered(&rules, &info("x.gif", "cdn.ads.example", Some(500)), ""));
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.ads.example", Some(5_000)), ""), "too large");
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.example", Some(500)), ""), "other host");
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.ads.example", None), ""), "an unknown size proves nothing");
    let off = vec![FilterRule { enabled: false, ..rules[0].clone() }];
    assert!(!is_filtered(&off, &info("x.gif", "cdn.ads.example", Some(500)), ""), "disabled rule");
    let min = when(|c| c.min_size = Some(10));
    assert!(matches(&min, &info("a", "h", Some(10)), ""));
    assert!(!matches(&min, &info("a", "h", Some(9)), ""));
    assert!(!matches(&min, &info("a", "h", None), ""));
}

#[test]
fn bad_regex_never_matches() {
    let link = info("anything.zip", "example.org", Some(1));
    for pattern in ["(unclosed", "[z-a]", r"\w{1000}{1000}"] {
        let c = when(|c| c.file_name = Some(TextMatch::Regex(pattern.into())));
        assert!(!matches(&c, &link, ""), "{pattern}");
    }
    // A good one is used as written: case-sensitive unless the pattern says otherwise.
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"^any\w+\.zip$".into())));
    assert!(matches(&c, &link, ""));
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"^ANY".into())));
    assert!(!matches(&c, &link, ""));
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"(?i)^ANY".into())));
    assert!(matches(&c, &link, ""));
}

#[test]
fn wildcard_matches_star_and_question() {
    let link = info("Movie.Part1.RAR", "files.example.org", Some(1));
    let name = |p: &str| when(|c| c.file_name = Some(TextMatch::Wildcard(p.into())));
    assert!(matches(&name("movie.part?.rar"), &link, ""), "case-insensitive, ? is one character");
    assert!(matches(&name("*.rar"), &link, ""));
    assert!(!matches(&name("movie"), &link, ""), "the whole name must match");
    assert!(!matches(&name("movie.part??.rar"), &link, ""));
    let source = when(|c| c.source_url = Some(TextMatch::Wildcard("https://*.example.org/*".into())));
    assert!(matches(&source, &link, "https://forum.example.org/thread/1"));
    assert!(!matches(&source, &link, "https://example.com/x"));
}

// ---------------------------------------------------------------- harness

/// Longest any single wait may take before the test fails.
const WAIT: Duration = Duration::from_secs(10);

struct Harness {
    engine: Engine,
    rx: Receiver<EngineEvent>,
    server: TestServer,
    data: TempDir,
}

fn config(data: &Path, registry: Registry) -> EngineConfig {
    EngineConfig {
        data_dir: data.join("engine"),
        default_download_dir: data.join("dl"),
        secrets: Arc::new(MemorySecrets::default()),
        retry_scale_ms: Some(10),
        registry: Arc::new(registry),
    }
}

async fn harness() -> Harness {
    harness_with(Registry::with_builtin()).await
}

async fn harness_with(registry: Registry) -> Harness {
    let data = TempDir::new().unwrap();
    let engine = Engine::open(config(data.path(), registry)).await.unwrap();
    let rx = engine.subscribe();
    let h = Harness { engine, rx, server: TestServer::start().await, data };
    h.settings(|s| s.general.max_chunks = 1).await;
    h
}

fn request(text: &str) -> AddLinksRequest {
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

impl Harness {
    async fn settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.engine.snapshot().await.settings;
        f(&mut s);
        self.engine.update_settings(s).await.unwrap();
    }

    fn file(&self, path: &str, len: usize, seed: u8) -> String {
        self.server.add_file(path, pattern_bytes(len, seed), Behaviour::default())
    }

    /// A URL on the test server that answers 404.
    fn missing(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.server.port())
    }

    async fn add(&self, text: &str) {
        self.engine.add_links(request(text)).await.unwrap();
    }

    async fn add_as(&self, package: &str, urls: &[&str]) {
        let req = AddLinksRequest { package_name: Some(package.into()), ..request(&urls.join("\n")) };
        self.engine.add_links(req).await.unwrap();
    }

    /// The first snapshot for which `f` holds, re-checked after every event.
    async fn until(&mut self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
        until_on(&self.engine, &mut self.rx, what, f).await
    }

    /// Waits until no link is being checked any more and `count` links exist.
    async fn checked(&mut self, count: usize) -> Snapshot {
        self.until(&format!("{count} links checked"), |s| {
            s.links.len() == count && s.links.iter().all(|l| l.state != LinkState::Checking)
        })
        .await
    }

    fn folder(&self) -> PathBuf {
        self.data.path().join("dl")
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
            Err(_) => panic!("timed out waiting for {what}; links: {:?}", describe(&snap)),
        }
    }
}

fn describe(snap: &Snapshot) -> Vec<(String, LinkState, Availability, ListKind)> {
    snap.links.iter().map(|l| (l.name.clone(), l.state.clone(), l.availability, list_of(snap, l))).collect()
}

fn list_of(snap: &Snapshot, l: &LinkInfo) -> ListKind {
    snap.packages.iter().find(|p| p.id == l.package_id).expect("package of link").list
}

fn packages(snap: &Snapshot, list: ListKind) -> Vec<&PackageInfo> {
    snap.packages.iter().filter(|p| p.list == list).collect()
}

fn package<'a>(snap: &'a Snapshot, list: ListKind, name: &str) -> &'a PackageInfo {
    packages(snap, list).into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no package {name} in {list:?}"))
}

fn link(snap: &Snapshot, id: LinkId) -> &LinkInfo {
    snap.links.iter().find(|l| l.id == id).expect("link in snapshot")
}

fn named<'a>(snap: &'a Snapshot, name: &str) -> &'a LinkInfo {
    snap.links.iter().find(|l| l.name == name).unwrap_or_else(|| panic!("no link {name}: {:?}", describe(snap)))
}

/// Link names of a package, in its order.
fn names(snap: &Snapshot, p: &PackageInfo) -> Vec<String> {
    p.links.iter().map(|id| link(snap, *id).name.clone()).collect()
}

fn in_list(snap: &Snapshot, list: ListKind) -> Vec<String> {
    packages(snap, list).into_iter().flat_map(|p| names(snap, p)).collect()
}

// ---------------------------------------------------------------- the grabber flow

#[tokio::test]
async fn pasted_links_land_in_grabber_checked_and_grouped() {
    let mut h = harness().await;
    let parts: Vec<String> =
        (1..=3).map(|i| h.file(&format!("/movie.part{i}.rar"), 1_000 * i, i as u8)).collect();
    let iso = h.file("/debian-13.iso", 4_321, 9);
    let text = format!("Parts: {}, {} and {}.\nAlso see <{iso}>", parts[0], parts[1], parts[2]);
    let mut rx = h.engine.subscribe();
    h.add(&text).await;
    // Shown at once, before any check: the first links event has them all, checking.
    let first = loop {
        match rx.recv().await.unwrap() {
            EngineEvent::LinksUpserted(links) => break links,
            _ => continue,
        }
    };
    assert_eq!(first.len(), 4);
    assert!(first.iter().all(|l| l.state == LinkState::Checking), "{first:?}");

    let snap = h.checked(4).await;
    let grabber = packages(&snap, ListKind::Grabber);
    assert_eq!(grabber.len(), 2, "{:?}", describe(&snap));
    assert!(packages(&snap, ListKind::Downloads).is_empty());
    let movie = package(&snap, ListKind::Grabber, "movie");
    assert_eq!(names(&snap, movie), ["movie.part1.rar", "movie.part2.rar", "movie.part3.rar"]);
    let debian = package(&snap, ListKind::Grabber, "debian-13");
    assert_eq!(names(&snap, debian), ["debian-13.iso"]);
    assert_eq!(movie.save_to, h.folder().display().to_string());
    for (i, id) in movie.links.iter().enumerate() {
        let l = link(&snap, *id);
        assert_eq!((l.availability, l.size, &l.state), (Availability::Online, Some(1_000 * (i as u64 + 1)), &LinkState::Queued));
        assert_eq!(l.resumable, Some(true));
    }
    let l = link(&snap, debian.links[0]);
    assert_eq!((l.availability, l.size), (Availability::Online, Some(4_321)));
    // A check never downloads.
    assert_eq!(h.server.hits("/debian-13.iso"), 0);
    // Text without any link is refused, and changes nothing.
    let err = h.engine.add_links(request("nothing to see, mailto:x@example.org")).await.unwrap_err();
    assert!(err.to_string().contains("No links"), "{err}");
    assert_eq!(h.engine.snapshot().await.links.len(), 4);
}

#[tokio::test]
async fn duplicate_links_are_not_added_twice() {
    let mut h = harness().await;
    let a = h.file("/a.bin", 100, 1);
    let b = h.file("/b.bin", 100, 2);
    h.add(&a).await;
    h.checked(1).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    // The same paste twice at once: the engine handles one after the other.
    let (x, y) = tokio::join!(h.add(&b), h.add(&b));
    let _ = (x, y);
    // `a` is in Downloads; a spelling with another host case, a fragment and the default
    // port is still `a`. `b` is in the Grabber.
    let variant = format!("{}#again", a.replacen("http://", "HTTP://", 1));
    h.engine.add_links(request(&format!("{a} {variant} {b}"))).await.unwrap();
    // `add_links` returns once the paste is handled, so the count is final here.
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.links.len(), 2, "{:?}", describe(&snap));
    assert_eq!(in_list(&snap, ListKind::Downloads), ["a.bin"]);
    assert_eq!(in_list(&snap, ListKind::Grabber), ["b.bin"]);
    h.checked(2).await;
}

#[tokio::test]
async fn same_file_name_twice_in_package_gets_unique_names() {
    let mut h = harness().await;
    let one = h.file("/x/a.zip", 100, 1);
    let two = h.file("/y/a.zip", 200, 2);
    h.add_as("p", &[&one, &two]).await;
    let snap = h.checked(2).await;
    let p = package(&snap, ListKind::Grabber, "p");
    assert_eq!(names(&snap, p), ["a.zip", "a (2).zip"]);
    // A third arrives later.
    let three = h.file("/z/a.zip", 300, 3);
    h.add_as("p", &[&three]).await;
    let snap = h.checked(3).await;
    let p = package(&snap, ListKind::Grabber, "p");
    assert_eq!(names(&snap, p), ["a.zip", "a (2).zip", "a (3).zip"]);
    let sizes: Vec<Option<u64>> = p.links.iter().map(|id| link(&snap, *id).size).collect();
    assert_eq!(sizes, [Some(100), Some(200), Some(300)], "each name stays with its own link");
}

#[tokio::test]
async fn unsupported_scheme_is_shown_not_dropped() {
    let mut h = harness().await;
    let ok = h.file("/ok.bin", 100, 1);
    h.add(&format!("ftp://127.0.0.1:{}/f.iso {ok}", h.server.port())).await;
    let snap = h.checked(2).await;
    let ftp = named(&snap, "f.iso");
    assert_eq!((ftp.availability, &ftp.state), (Availability::Unsupported, &LinkState::Queued));
    h.engine.confirm(Selection::default()).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(in_list(&snap, ListKind::Grabber), ["f.iso"]);
    assert_eq!(in_list(&snap, ListKind::Downloads), ["ok.bin"]);
}

/// An http link with no plugin for it is `Unsupported` too, and never sent a request,
/// not even the check's HEAD.
#[tokio::test]
async fn unsupported_link_is_never_fetched() {
    let mut h = harness_with(Registry::with(Vec::new())).await;
    let url = h.file("/never.bin", 100, 1);
    h.add(&url).await;
    let snap = h.checked(1).await;
    assert_eq!(snap.links[0].availability, Availability::Unsupported);
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("stopped", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(h.server.requests("/never.bin"), 0);
    assert_eq!(in_list(&h.engine.snapshot().await, ListKind::Grabber), ["never.bin"]);
}

#[tokio::test]
async fn offline_links_stay_in_grabber_on_confirm() {
    let mut h = harness().await;
    let gone = h.missing("/gone.bin");
    let here = h.file("/here.bin", 100, 1);
    h.add(&format!("{gone}\n{here}")).await;
    let snap = h.checked(2).await;
    assert_eq!(named(&snap, "gone.bin").availability, Availability::Offline);
    h.engine.confirm(Selection::default()).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(in_list(&snap, ListKind::Grabber), ["gone.bin"]);
    assert_eq!(in_list(&snap, ListKind::Downloads), ["here.bin"]);
}

#[tokio::test]
async fn partly_movable_package_is_split_on_confirm() {
    let mut h = harness().await;
    let a = h.file("/a.bin", 100, 1);
    let gone = h.missing("/gone.bin");
    let b = h.file("/b.bin", 100, 2);
    let ftp = format!("ftp://127.0.0.1:{}/c.bin", h.server.port());
    h.add_as("p", &[&a, &gone, &b, &ftp]).await;
    let snap = h.checked(4).await;
    let grabbed = package(&snap, ListKind::Grabber, "p").id;
    // Selecting one link confirms only what is movable of the selection.
    let only_a = Selection { packages: vec![], links: vec![named(&snap, "a.bin").id] };
    h.engine.confirm(only_a).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(names(&snap, package(&snap, ListKind::Downloads, "p")), ["a.bin"]);
    assert_eq!(names(&snap, package(&snap, ListKind::Grabber, "p")), ["gone.bin", "b.bin", "c.bin"]);
    // The whole package: what can go joins the Downloads package of the same name and
    // folder, the rest stays in the same Grabber package.
    h.engine.confirm(Selection { packages: vec![grabbed], links: vec![] }).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(packages(&snap, ListKind::Downloads).len(), 1);
    assert_eq!(names(&snap, package(&snap, ListKind::Downloads, "p")), ["a.bin", "b.bin"]);
    let left = package(&snap, ListKind::Grabber, "p");
    assert_eq!(left.id, grabbed);
    assert_eq!(names(&snap, left), ["gone.bin", "c.bin"]);
}

#[tokio::test]
async fn confirm_moves_to_downloads_and_merges_same_package() {
    let mut h = harness().await;
    let a = h.file("/a.bin", 100, 1);
    let b = h.file("/b.bin", 100, 2);
    let c = h.file("/c.bin", 100, 3);
    h.add_as("p", &[&a]).await;
    h.checked(1).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    let first = package(&h.engine.snapshot().await, ListKind::Downloads, "p").id;
    h.add_as("p", &[&b]).await;
    // Same name, another folder: a package of its own.
    let elsewhere = h.data.path().join("elsewhere").display().to_string();
    let req = AddLinksRequest { package_name: Some("p".into()), save_to: Some(elsewhere.clone()), ..request(&c) };
    h.engine.add_links(req).await.unwrap();
    h.checked(3).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert!(packages(&snap, ListKind::Grabber).is_empty());
    let downloads = packages(&snap, ListKind::Downloads);
    assert_eq!(downloads.len(), 2, "{:?}", describe(&snap));
    assert_eq!(downloads[0].id, first);
    assert_eq!(names(&snap, downloads[0]), ["a.bin", "b.bin"]);
    assert_eq!((downloads[1].name.as_str(), downloads[1].save_to.as_str()), ("p", elsewhere.as_str()));
    assert_eq!(names(&snap, downloads[1]), ["c.bin"]);
}

/// A Grabber or Downloads package "p" in `folder` holding `links`, as stored lists.
fn stored_p(id: u64, list: ListKind, folder: &str, links: &[u64]) -> PackageInfo {
    PackageInfo {
        id: PackageId(id),
        list,
        name: "p".into(),
        save_to: folder.into(),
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

fn stored_l(id: u64, package: u64) -> LinkInfo {
    LinkInfo {
        id: LinkId(id),
        package_id: PackageId(package),
        url: format!("http://127.0.0.1:9/{id}.bin"),
        ..info(&format!("{id}.bin"), "127.0.0.1", Some(1))
    }
}

/// Opens an engine on these stored lists (each list's packages in the order given).
async fn engine_on(data: &TempDir, packages: Vec<PackageInfo>, links: Vec<LinkInfo>) -> Engine {
    {
        let store = Store::open(&data.path().join("engine")).unwrap();
        let upsert_packages = packages.into_iter().enumerate().map(|(i, p)| (p, i as i64)).collect();
        store.save_batch(&ChangeSet { upsert_links: links, upsert_packages, ..ChangeSet::default() }).unwrap();
    }
    Engine::open(config(data.path(), Registry::with_builtin())).await.unwrap()
}

fn order(snap: &Snapshot, package: u64) -> Vec<u64> {
    snap.packages.iter().find(|p| p.id == PackageId(package)).unwrap().links.iter().map(|l| l.0).collect()
}

#[tokio::test]
async fn confirm_appends_after_everything_in_the_downloads_package() {
    for (there, arriving, expected) in [(vec![5], vec![3], vec![5, 3]), (vec![9, 2, 5, 7], vec![6], vec![9, 2, 5, 7, 6])] {
        let data = TempDir::new().unwrap();
        let folder = data.path().join("dl").display().to_string();
        let links: Vec<LinkInfo> = there
            .iter()
            .map(|id| stored_l(*id, 1))
            .chain(arriving.iter().map(|id| stored_l(*id, 2)))
            .collect();
        let engine = engine_on(
            &data,
            vec![stored_p(1, ListKind::Downloads, &folder, &there), stored_p(2, ListKind::Grabber, &folder, &arriving)],
            links,
        )
        .await;
        engine.confirm(Selection::default()).await.unwrap();
        assert_eq!(order(&engine.snapshot().await, 1), expected);
        engine.shutdown().await;
    }
}

#[tokio::test]
async fn auto_add_keeps_paste_order_and_pastes_apart() {
    let (mut h, gate) = gated().await;
    h.settings(|s| {
        s.grabber.auto_add = true;
        s.grabber.check_per_host = 8;
    })
    .await;
    let url = |p: &str| format!("https://{GATE_HOST}/{p}");
    // a's check is held back, so b and c reach Downloads first.
    h.add_as("p", &[&url("wait/a.bin"), &url("now/b.bin"), &url("now/c.bin")]).await;
    h.until("b and c moved", |s| s.links.iter().filter(|l| list_of(s, l) == ListKind::Downloads).count() == 2).await;
    gate.open.add_permits(1);
    let snap = h.until("a moved", |s| in_list(s, ListKind::Downloads).len() == 3).await;
    assert_eq!(in_list(&snap, ListKind::Downloads), ["a.bin", "b.bin", "c.bin"]);
    // A second paste, again out of order, lands after the whole first one.
    h.add_as("p", &[&url("wait/e.bin"), &url("now/f.bin")]).await;
    h.until("f moved", |s| in_list(s, ListKind::Downloads).len() == 4).await;
    gate.open.add_permits(1);
    let snap = h.until("e moved", |s| in_list(s, ListKind::Downloads).len() == 5).await;
    assert_eq!(in_list(&snap, ListKind::Downloads), ["a.bin", "b.bin", "c.bin", "e.bin", "f.bin"]);
    assert_eq!(packages(&snap, ListKind::Downloads).len(), 1);
}

#[tokio::test]
async fn auto_add_skips_the_grabber() {
    let mut h = harness().await;
    h.settings(|s| s.grabber.auto_add = true).await;
    let here = h.file("/here.bin", 100, 1);
    let gone = h.missing("/gone.bin");
    h.add(&format!("{here} {gone}")).await;
    let snap = h.until("checked and moved", |s| {
        s.links.len() == 2 && s.links.iter().all(|l| l.state != LinkState::Checking)
            && in_list(s, ListKind::Downloads) == ["here.bin"]
    })
    .await;
    assert_eq!(named(&snap, "here.bin").availability, Availability::Online);
    assert_eq!(in_list(&snap, ListKind::Grabber), ["gone.bin"]);
    // Nothing starts by itself: auto add is not auto start.
    assert_eq!(snap.run_state, RunState::Stopped);
}

#[tokio::test]
async fn request_overrides_beat_rules() {
    let mut h = harness().await;
    let rule_folder = h.data.path().join("rule").display().to_string();
    let rule = PackagizerRule {
        name: "all".into(),
        enabled: true,
        when: RuleConditions::default(),
        then: RuleActions {
            save_to: Some(format!("{rule_folder}/<host>/<date:YYYY>")),
            package_name: Some("ruled <ext>".into()),
            priority: Some(Priority::Lowest),
            auto_extract: Some(false),
            enabled: Some(false),
            ..RuleActions::default()
        },
    };
    h.settings(|s| s.packagizer = vec![rule]).await;
    let a = h.file("/a.iso", 100, 1);
    let b = h.file("/b.iso", 100, 2);
    // `b` with the user's own choices; `a` with none, so the rule decides.
    let mine = h.data.path().join("mine").display().to_string();
    h.add(&a).await;
    let req = AddLinksRequest {
        package_name: Some("mine".into()),
        save_to: Some(mine.clone()),
        priority: Priority::Higher,
        auto_extract: Some(true),
        ..request(&b)
    };
    h.engine.add_links(req).await.unwrap();
    let snap = h.checked(2).await;
    let ruled = package(&snap, ListKind::Grabber, "ruled iso");
    let year = LocalDate::today().year;
    assert_eq!(ruled.save_to, format!("{rule_folder}/127.0.0.1/{year}"));
    assert!(!ruled.auto_extract);
    let a = named(&snap, "a.iso");
    assert_eq!((a.priority, a.enabled), (Priority::Lowest, false));

    let chosen = package(&snap, ListKind::Grabber, "mine");
    assert_eq!(chosen.save_to, mine);
    assert!(chosen.auto_extract);
    assert_eq!(chosen.priority, Priority::Higher);
    let b = named(&snap, "b.iso");
    assert_eq!(b.priority, Priority::Higher, "the request's priority, not the rule's");
    // What the request does not say, the rule still sets.
    assert!(!b.enabled);
}

#[tokio::test]
async fn auto_start_starts_engine() {
    let mut h = harness().await;
    let a = h.file("/a.bin", 2_000, 1);
    let req = AddLinksRequest { auto_start: true, ..request(&a) };
    h.engine.add_links(req).await.unwrap();
    let snap = h.until("downloaded", |s| s.links.iter().all(|l| l.state == LinkState::Finished)).await;
    assert_eq!(in_list(&snap, ListKind::Downloads), ["a.bin"]);
    assert_eq!(std::fs::read(h.folder().join("a.bin")).unwrap(), pattern_bytes(2_000, 1));

    // A packagizer rule can ask for the same.
    let rule = PackagizerRule {
        name: "start isos".into(),
        enabled: true,
        when: when(|c| c.extensions = vec!["iso".into()]),
        then: RuleActions { auto_start: Some(true), ..RuleActions::default() },
    };
    h.settings(|s| s.packagizer = vec![rule]).await;
    let iso = h.file("/b.iso", 2_000, 2);
    let other = h.file("/c.bin", 2_000, 3);
    h.add(&format!("{iso} {other}")).await;
    let snap = h.until("iso downloaded", |s| s.links.iter().any(|l| l.name == "b.iso" && l.state == LinkState::Finished)).await;
    assert_eq!(in_list(&snap, ListKind::Grabber), ["c.bin"], "only the rule's package was started");
}

#[tokio::test]
async fn filtered_link_is_gone_after_a_reopen() {
    let mut h = harness().await;
    let rule = FilterRule {
        name: "no gifs".into(),
        enabled: true,
        when: when(|c| c.file_name = Some(TextMatch::Wildcard("*.gif".into()))),
    };
    h.settings(|s| s.filters = vec![rule]).await;
    let gif = h.file("/ad.gif", 100, 1);
    let keep = h.file("/keep.bin", 100, 2);
    h.add(&format!("{gif} {keep}")).await;
    let snap = h.checked(1).await;
    assert_eq!(in_list(&snap, ListKind::Grabber), ["keep.bin"]);
    h.engine.shutdown().await;
    let engine = Engine::open(config(h.data.path(), Registry::with_builtin())).await.unwrap();
    let snap = engine.snapshot().await;
    assert_eq!(in_list(&snap, ListKind::Grabber), ["keep.bin"], "{:?}", describe(&snap));
    engine.shutdown().await;
}

// ---------------------------------------------------------------- pages and re-checks

#[tokio::test]
async fn web_page_scan_adds_found_files() {
    let mut h = harness().await;
    // Links found on the page have the page as their source.
    let rule = PackagizerRule {
        name: "from the index".into(),
        enabled: true,
        when: when(|c| c.source_url = Some(TextMatch::Wildcard("*/index.html".into()))),
        then: RuleActions { priority: Some(Priority::Highest), ..RuleActions::default() },
    };
    h.settings(|s| s.packagizer = vec![rule]).await;
    let a = h.file("/files/a.zip", 100, 1);
    h.file("/files/b.zip", 200, 2);
    let page = h.server.add_page(
        "/index.html",
        &format!(r#"<a href="{a}">a</a> <a href="/files/b.zip">b</a> <a href="/about">about</a>"#),
    );
    h.add_as("mine", &[&page]).await;
    let snap = h.checked(1).await;
    let page_link = named(&snap, "index.html").clone();
    assert_eq!(page_link.availability, Availability::WebPage);
    h.engine.scan_page(page_link.id).await;
    let snap = h
        .until("the files found and checked", |s| {
            s.links.len() == 2
                && s.links.iter().all(|l| l.state != LinkState::Checking && l.name != "index.html")
        })
        .await;
    let p = package(&snap, ListKind::Grabber, "mine");
    assert_eq!(p.id, page_link.package_id, "found files join the page's package");
    assert_eq!(names(&snap, p), ["a.zip", "b.zip"]);
    for (id, size) in p.links.iter().zip([100, 200]) {
        let l = link(&snap, *id);
        assert_eq!((l.availability, l.size, l.priority), (Availability::Online, Some(size), Priority::Highest));
    }
    assert_eq!(packages(&snap, ListKind::Grabber).len(), 1);
}

#[tokio::test]
async fn a_scan_that_finds_nothing_keeps_the_page_and_warns() {
    let mut h = harness().await;
    let page = h.server.add_page("/empty.html", r#"<p>Nothing to see</p> <a href="/about">about</a>"#);
    h.add(&page).await;
    let snap = h.checked(1).await;
    let id = snap.links[0].id;
    let mut rx = h.engine.subscribe();
    h.engine.scan_page(id).await;
    let warning = loop {
        match tokio::time::timeout(WAIT, rx.recv()).await.expect("a warning").unwrap() {
            EngineEvent::Notice(Notice::Warning { text }) => break text,
            _ => continue,
        }
    };
    assert!(warning.contains("No file links"), "{warning}");
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.links.len(), 1);
    let l = link(&snap, id);
    assert_eq!((l.availability, &l.state), (Availability::WebPage, &LinkState::Queued));
}

#[tokio::test]
async fn download_anyway_treats_page_as_file() {
    let mut h = harness().await;
    let html = "<html><body>the page itself</body></html>";
    let page = h.server.add_page("/page.html", html);
    h.add(&page).await;
    let snap = h.checked(1).await;
    let id = snap.links[0].id;
    // A web page cannot be confirmed as it is.
    h.engine.confirm(Selection::default()).await.unwrap();
    assert_eq!(in_list(&h.engine.snapshot().await, ListKind::Grabber), ["page.html"]);
    h.engine.download_anyway(id).await;
    assert_eq!(link(&h.engine.snapshot().await, id).availability, Availability::Online);
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("downloaded", |s| link(s, id).state == LinkState::Finished).await;
    assert_eq!(std::fs::read_to_string(h.folder().join("page.html")).unwrap(), html);
}

#[tokio::test]
async fn recheck_checks_grabber_links_again() {
    let mut h = harness().await;
    let later = h.missing("/later.bin");
    let moved = h.file("/moved.bin", 100, 1);
    h.add(&moved).await;
    h.checked(1).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    h.add(&later).await;
    let snap = h.checked(2).await;
    let (later_id, moved_id) = (named(&snap, "later.bin").id, named(&snap, "moved.bin").id);
    assert_eq!(link(&snap, later_id).availability, Availability::Offline);
    let asked_before = h.server.requests("/moved.bin");

    h.file("/later.bin", 321, 2);
    let mut rx = h.engine.subscribe();
    h.engine.recheck(Selection { packages: vec![], links: vec![later_id, moved_id] }).await;
    // Shown as checking again at once.
    assert_eq!(link(&h.engine.snapshot().await, later_id).state, LinkState::Checking);
    let snap = until_on(&h.engine, &mut rx, "online", |s| link(s, later_id).state != LinkState::Checking).await;
    let l = link(&snap, later_id);
    assert_eq!((l.availability, l.size), (Availability::Online, Some(321)));
    // A Downloads link is not the grabber's to check.
    assert_eq!(h.server.requests("/moved.bin"), asked_before);
    assert_eq!(link(&snap, moved_id).state, LinkState::Queued);
}

#[tokio::test]
async fn a_renamed_grabber_link_keeps_its_name_through_recheck() {
    let mut h = harness().await;
    let x = h.file("/x.bin", 100, 1);
    h.add(&x).await;
    let snap = h.checked(1).await;
    let id = snap.links[0].id;
    h.engine.update_link(ferrofetch_shared::LinkPatch { id, name: Some("mine.bin".into()), comment: None }).await;
    let mut rx = h.engine.subscribe();
    h.engine.recheck(Selection { packages: vec![], links: vec![id] }).await;
    let snap = until_on(&h.engine, &mut rx, "rechecked", |s| link(s, id).state != LinkState::Checking).await;
    assert_eq!(link(&snap, id).name, "mine.bin");
    assert_eq!(link(&snap, id).size, Some(100), "the facts are still refreshed");
}

#[tokio::test]
async fn a_partly_downloaded_link_moved_into_the_grabber_keeps_name_and_files() {
    const LEN: usize = 400_000;
    let mut h = harness().await;
    let slow = Behaviour { throttle_bps: Some(200_000), ..Behaviour::default() };
    let r = h.server.add_file("/r.bin", pattern_bytes(LEN, 1), slow);
    h.add_as("dl", &[&r]).await;
    let snap = h.checked(1).await;
    let id = snap.links[0].id;
    h.engine.confirm(Selection::default()).await.unwrap();
    h.engine.start().await;
    h.until("some loaded", |s| link(s, id).bytes_loaded >= LEN as u64 / 4).await;
    h.engine.stop().await;
    // Named as the "rename" policy would have saved it; the `.part` follows the name.
    h.engine.update_link(ferrofetch_shared::LinkPatch { id, name: Some("r (2).bin".into()), comment: None }).await;
    let part = h.folder().join("r (2).bin.part");
    assert!(part.exists());
    // Into a Grabber package with the same folder: no file moves.
    let g = h.file("/g.bin", 100, 2);
    h.add_as("g", &[&g]).await;
    let snap = h.checked(2).await;
    let grabbed = package(&snap, ListKind::Grabber, "g").id;
    let into = ferrofetch_shared::MoveTarget::IntoPackage { package: grabbed, index: 0 };
    h.engine.move_items(Selection { packages: vec![], links: vec![id] }, into).await;
    let mut rx = h.engine.subscribe();
    h.engine.recheck(Selection { packages: vec![grabbed], links: vec![] }).await;
    let snap = until_on(&h.engine, &mut rx, "rechecked", |s| s.links.iter().all(|l| l.state != LinkState::Checking)).await;
    assert_eq!(link(&snap, id).name, "r (2).bin");
    assert!(part.exists(), "the .part is still the link's");
    assert!(!h.folder().join("r.bin.part").exists());
}

#[tokio::test]
async fn links_whose_check_was_cut_off_are_checked_at_open() {
    let data = TempDir::new().unwrap();
    let server = TestServer::start().await;
    let url = server.add_file("/a.bin", pattern_bytes(300, 1), Behaviour::default());
    {
        // As the last shutdown left it: added, never checked to the end.
        let store = Store::open(&data.path().join("engine")).unwrap();
        let link = LinkInfo { url, name: "a.bin".into(), availability: Availability::Unknown, ..info("a.bin", "127.0.0.1", None) };
        let package = PackageInfo {
            id: PackageId(1),
            list: ListKind::Grabber,
            name: "a".into(),
            save_to: data.path().join("dl").display().to_string(),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: None,
            auto_extract: false,
            extract_state: ExtractState::Idle,
            links: vec![LinkId(1)],
            added_at: 0,
            finish_announced: false,
            extracted: Vec::new(),
        };
        let changes = ChangeSet { upsert_links: vec![link], upsert_packages: vec![(package, 0)], ..ChangeSet::default() };
        store.save_batch(&changes).unwrap();
    }
    let engine = Engine::open(config(data.path(), Registry::with_builtin())).await.unwrap();
    let mut rx = engine.subscribe();
    let snap = until_on(&engine, &mut rx, "checked", |s| s.links[0].availability != Availability::Unknown).await;
    let l = &snap.links[0];
    assert_eq!((l.availability, l.size, &l.state), (Availability::Online, Some(300), &LinkState::Queued));
    assert_eq!(server.requests("/a.bin"), 1, "one check, no download");
    engine.shutdown().await;
}

// ---------------------------------------------------------------- checksum files

fn crc_hex(bytes: &[u8]) -> String {
    format!("{:08x}", crc32fast::hash(bytes))
}

/// Every state the event stream announces per link name, in order, without repeats.
fn track_states(seen: &mut Vec<(String, LinkState)>, event: &EngineEvent) {
    if let EngineEvent::LinksUpserted(links) = event {
        for l in links {
            let last = seen.iter().rev().find(|(n, _)| *n == l.name).map(|(_, s)| s.clone());
            if last.as_ref() != Some(&l.state) {
                seen.push((l.name.clone(), l.state.clone()));
            }
        }
    }
}

/// States seen until the engine stops after a run.
async fn states_until_stopped(rx: &mut Receiver<EngineEvent>) -> Vec<(String, LinkState)> {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(EngineEvent::RunStateChanged(RunState::Stopped)) => return,
                Ok(e) => track_states(&mut seen, &e),
                Err(RecvError::Lagged(_)) => panic!("lagged"),
                Err(RecvError::Closed) => panic!("closed"),
            }
        }
    })
    .await
    .expect("the run to end");
    seen
}

fn position(seen: &[(String, LinkState)], name: &str, f: impl Fn(&LinkState) -> bool) -> usize {
    seen.iter().position(|(n, s)| n == name && f(s)).unwrap_or_else(|| panic!("{name} never got there: {seen:?}"))
}

fn is_checksum_failure(s: &LinkState) -> bool {
    matches!(s, LinkState::Failed { reason } if reason.to_lowercase().contains("checksum"))
}

#[tokio::test]
async fn checksum_file_in_package_verifies_siblings() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    let a = pattern_bytes(5_000, 1);
    let a_url = h.server.add_file("/p/a.bin", a.clone(), Behaviour::default());
    // Listed in another letter case, with a comment line, as such files often are.
    let sfv = format!("; made by hand\r\nA.BIN {}\r\n", crc_hex(&a).to_uppercase());
    let sfv_url = h.server.add_file("/p/files.sfv", sfv.into_bytes(), Behaviour::default());
    // The checksum file comes last in the package, yet is downloaded first.
    h.add_as("p", &[&a_url, &sfv_url]).await;
    h.checked(2).await;
    assert!(h.engine.snapshot().await.links.iter().all(|l| l.checksum.is_none()));
    h.engine.confirm(Selection::default()).await.unwrap();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let seen = states_until_stopped(&mut rx).await;
    let first_started = seen.iter().find(|(_, s)| *s == LinkState::Downloading).map(|(n, _)| n.as_str());
    assert_eq!(first_started, Some("files.sfv"), "{seen:?}");
    let snap = h.engine.snapshot().await;
    let a_link = named(&snap, "a.bin");
    assert_eq!(a_link.state, LinkState::Finished);
    let sum = a_link.checksum.as_ref().expect("a.bin got the listed checksum");
    assert_eq!(sum.hex, crc_hex(&a));
    assert_eq!(std::fs::read(h.folder().join("a.bin")).unwrap(), a);

    // A wrong entry: the sibling's own download does not match, and it fails.
    let b = pattern_bytes(5_000, 2);
    let b_url = h.server.add_file("/q/b.bin", b, Behaviour::default());
    let wrong = h.server.add_file("/q/q.sfv", b"b.bin 00000000\n".to_vec(), Behaviour::default());
    h.add_as("q", &[&b_url, &wrong]).await;
    h.checked(4).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    states_until_stopped(&mut rx).await;
    let snap = h.engine.snapshot().await;
    assert!(is_checksum_failure(&named(&snap, "b.bin").state), "{:?}", describe(&snap));
    assert_eq!(named(&snap, "q.sfv").state, LinkState::Finished);
}

#[tokio::test]
async fn a_sibling_finished_before_its_checksum_file_is_verified_then() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 2).await;
    let a = pattern_bytes(3_000, 1);
    let a_url = h.server.add_file("/a.bin", a.clone(), Behaviour::default());
    // Wrong, and slow enough that a.bin is long finished when it arrives.
    let mut sfv = "; padding\n".repeat(60);
    sfv.push_str("a.bin 00000001\n");
    let slow = Behaviour { throttle_bps: Some(1_500), ..Behaviour::default() };
    let sfv_url = h.server.add_file("/sums.sfv", sfv.into_bytes(), slow);
    h.add_as("p", &[&a_url, &sfv_url]).await;
    h.checked(2).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let mut notices = Vec::new();
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await.unwrap() {
                EngineEvent::RunStateChanged(RunState::Stopped) => break,
                EngineEvent::Notice(n) => notices.push(n),
                e => track_states(&mut seen, &e),
            }
        }
    })
    .await
    .expect("the run to end");
    let a_finished = position(&seen, "a.bin", |s| *s == LinkState::Finished);
    let a_failed = position(&seen, "a.bin", is_checksum_failure);
    let sums_finished = position(&seen, "sums.sfv", |s| *s == LinkState::Finished);
    assert!(a_finished < a_failed, "{seen:?}");
    // The checksum file is finished only once the verification has reported.
    assert!(a_failed < sums_finished, "{seen:?}");
    assert_eq!(std::fs::read(h.folder().join("a.bin")).unwrap(), a, "the file is left on disk");
    assert!(!notices.iter().any(|n| matches!(n, Notice::PackageFinished { .. })), "{notices:?}");
    assert!(notices.iter().any(|n| matches!(n, Notice::PackageFailed { .. })), "{notices:?}");
}

#[tokio::test]
async fn a_download_running_when_its_checksum_arrives_is_verified_at_its_end() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 3).await;
    let good = pattern_bytes(6_000, 1);
    let bad = pattern_bytes(6_000, 2);
    let slow = Behaviour { throttle_bps: Some(12_000), ..Behaviour::default() };
    let good_url = h.server.add_file("/good.bin", good.clone(), slow.clone());
    let bad_url = h.server.add_file("/bad.bin", bad.clone(), slow);
    // bad.bin is listed with good.bin's checksum.
    let sums = format!("good.bin {}\nbad.bin {}\n", crc_hex(&good), crc_hex(&good));
    let sums_url = h.server.add_file("/sums.sfv", sums.into_bytes(), Behaviour::default());
    // Three slots: all start together, and the checksum file is done long before the
    // slow downloads, which started without a checksum.
    h.add_as("p", &[&good_url, &bad_url, &sums_url]).await;
    h.checked(3).await;
    h.engine.confirm(Selection::default()).await.unwrap();
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let seen = states_until_stopped(&mut rx).await;
    let sums_done = position(&seen, "sums.sfv", |s| *s == LinkState::Finished);
    for name in ["good.bin", "bad.bin"] {
        assert!(position(&seen, name, |s| *s == LinkState::Downloading) < sums_done, "{seen:?}");
    }
    let snap = h.engine.snapshot().await;
    let good_link = named(&snap, "good.bin");
    assert_eq!(good_link.state, LinkState::Finished, "{seen:?}");
    assert_eq!(good_link.checksum.as_ref().unwrap().hex, crc_hex(&good));
    assert!(is_checksum_failure(&named(&snap, "bad.bin").state), "{seen:?}");
    assert_eq!(std::fs::read(h.folder().join("bad.bin")).unwrap(), bad, "the file is left on disk");
}

// ---------------------------------------------------------------- a huge paste

/// Answers every check at once, without a network: only the engine's own cost is left.
struct Instant;

const INSTANT_HOST: &str = "instant.test";

#[async_trait::async_trait]
impl HostPlugin for Instant {
    fn id(&self) -> &'static str {
        "instant"
    }
    fn handles(&self, url: &Url) -> bool {
        url.host_str() == Some(INSTANT_HOST)
    }
    fn rules(&self, _host: &str) -> HostRules {
        HostRules::default()
    }
    async fn crawl(&self, _cx: &PluginContext, _url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(Vec::new())
    }
    async fn check(&self, _cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        // `download?id=N` is named `file-N.bin` by the "server", as hosters do.
        let id = url.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.into_owned());
        let name = match id {
            Some(id) => format!("file-{id}.bin"),
            None => url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default().to_string(),
        };
        Ok(CheckResult { name, size: Some(1), availability: Availability::Online, resumable: Some(true), checksum: None })
    }
    async fn resolve(&self, _cx: &PluginContext, url: &Url, _answer: Option<String>) -> Result<Resolved, PluginError> {
        Ok(Resolved::Ready(DownloadTarget { url: url.clone(), headers: Vec::new(), cookies: Vec::new() }))
    }
}

#[tokio::test]
async fn a_huge_paste_reaches_the_list_in_a_few_batches() {
    const LINKS: usize = 10_000;
    let mut h = harness_with(Registry::with(vec![Arc::new(Instant)])).await;
    h.settings(|s| s.grabber.check_parallel = 16).await;
    // Every file its own package by name, the costliest grouping.
    let text: String = (0..LINKS).map(|i| format!("https://{INSTANT_HOST}/file-{i}.bin\n")).collect();
    let mut rx = h.engine.subscribe();
    h.engine.add_links(request(&text)).await.unwrap();
    let mut link_events = 0;
    let mut checked = std::collections::HashSet::new();
    tokio::time::timeout(Duration::from_secs(60), async {
        while checked.len() < LINKS {
            match rx.recv().await {
                Ok(EngineEvent::LinksUpserted(links)) => {
                    link_events += 1;
                    checked.extend(links.iter().filter(|l| l.availability == Availability::Online).map(|l| l.id));
                }
                Ok(_) => {}
                Err(e) => panic!("the event stream could not keep up: {e:?}"),
            }
        }
    })
    .await
    .expect("all checked");
    // One event for the paste, then one per batch of reports, not one per link.
    assert!(link_events < LINKS / 20, "{link_events} link events for {LINKS} links");
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.links.len(), LINKS);
    assert_eq!(packages(&snap, ListKind::Grabber).len(), LINKS);
    assert!(snap.links.iter().all(|l| l.state == LinkState::Queued));
    // Pasting it all again adds nothing.
    h.engine.add_links(request(&text)).await.unwrap();
    assert_eq!(h.engine.snapshot().await.links.len(), LINKS);
    let _ = &mut h.rx;
}

#[tokio::test]
async fn a_huge_paste_of_one_url_name_is_named_and_regrouped_quickly() {
    const LINKS: usize = 10_000;
    let mut h = harness_with(Registry::with(vec![Arc::new(Instant)])).await;
    h.settings(|s| s.grabber.check_parallel = 16).await;
    let text: String = (0..LINKS).map(|i| format!("https://{INSTANT_HOST}/download?id={i}\n")).collect();
    // Generous: only a hang (quadratic naming or regrouping) misses it.
    let guard = Duration::from_secs(120);
    tokio::time::timeout(guard, h.engine.add_links(request(&text))).await.expect("the paste took too long").unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.links.len(), LINKS);
    let names: std::collections::HashSet<&str> = snap.links.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names.len(), LINKS, "every link has its own name");
    assert!(names.contains("download") && names.contains(format!("download ({LINKS})").as_str()));
    // After the checks every link has the server's name and leaves the shared package.
    let mut rx = h.engine.subscribe();
    let snap = tokio::time::timeout(
        guard,
        until_on_for(&h.engine, &mut rx, guard, |s| s.links.iter().all(|l| l.state != LinkState::Checking)),
    )
    .await
    .expect("the checks took too long");
    assert_eq!(snap.links.len(), LINKS);
    assert_eq!(packages(&snap, ListKind::Grabber).len(), LINKS);
    assert!(snap.links.iter().all(|l| l.name.starts_with("file-")));
    let _ = &mut h.rx;
}

/// `until_on` with its own deadline, for waits longer than `WAIT`.
async fn until_on_for(
    engine: &Engine,
    rx: &mut Receiver<EngineEvent>,
    limit: Duration,
    f: impl Fn(&Snapshot) -> bool,
) -> Snapshot {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let snap = engine.snapshot().await;
        if f(&snap) {
            return snap;
        }
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(_)) | Ok(Err(RecvError::Lagged(_))) => {}
            Ok(Err(RecvError::Closed)) => panic!("event stream closed"),
            Err(_) => panic!("timed out"),
        }
    }
}

// ---------------------------------------------------------------- changes while checking

/// Checks of `/wait/...` links wait until the test lets one through; others answer at
/// once. Every check finds the link online.
struct Gate {
    open: tokio::sync::Semaphore,
    /// When set, downloads are served from here (the test server) under the same path.
    serve_from: std::sync::Mutex<Option<String>>,
}

impl Gate {
    fn new(permits: usize) -> Arc<Gate> {
        Arc::new(Gate { open: tokio::sync::Semaphore::new(permits), serve_from: Default::default() })
    }
}

const GATE_HOST: &str = "gate.test";

#[async_trait::async_trait]
impl HostPlugin for Gate {
    fn id(&self) -> &'static str {
        "gate"
    }
    fn handles(&self, url: &Url) -> bool {
        url.host_str() == Some(GATE_HOST)
    }
    fn rules(&self, _host: &str) -> HostRules {
        HostRules::default()
    }
    async fn crawl(&self, _cx: &PluginContext, _url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(Vec::new())
    }
    async fn check(&self, cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        if url.path().starts_with("/wait/") {
            self.open.acquire().await.expect("gate").forget();
        }
        Instant.check(cx, url).await
    }
    async fn resolve(&self, cx: &PluginContext, url: &Url, answer: Option<String>) -> Result<Resolved, PluginError> {
        let base = self.serve_from.lock().unwrap().clone();
        match base {
            Some(base) => {
                let url = Url::parse(&format!("{base}{}", url.path())).unwrap();
                Ok(Resolved::Ready(DownloadTarget { url, headers: Vec::new(), cookies: Vec::new() }))
            }
            None => Instant.resolve(cx, url, answer).await,
        }
    }
}

async fn gated() -> (Harness, Arc<Gate>) {
    let gate = Gate::new(0);
    let h = harness_with(Registry::with(vec![gate.clone()])).await;
    (h, gate)
}

#[tokio::test]
async fn a_link_moved_while_checked_stays_where_the_user_put_it() {
    let (mut h, gate) = gated().await;
    h.add_as("target", &[&format!("https://{GATE_HOST}/now/t.bin")]).await;
    h.checked(1).await;
    h.add(&format!("https://{GATE_HOST}/wait/w.bin")).await;
    let snap = h.engine.snapshot().await;
    let (w, target) = (named(&snap, "w.bin").id, package(&snap, ListKind::Grabber, "target").id);
    assert_eq!(link(&snap, w).state, LinkState::Checking);
    let into = ferrofetch_shared::MoveTarget::IntoPackage { package: target, index: 1 };
    h.engine.move_items(Selection { packages: vec![], links: vec![w] }, into).await;
    gate.open.add_permits(1);
    let snap = h.checked(2).await;
    assert_eq!(link(&snap, w).package_id, target);
    assert_eq!(names(&snap, package(&snap, ListKind::Grabber, "target")), ["t.bin", "w.bin"]);
    assert_eq!(packages(&snap, ListKind::Grabber).len(), 1, "{:?}", describe(&snap));
}

#[tokio::test]
async fn a_check_ending_for_a_removed_link_changes_nothing() {
    let (mut h, gate) = gated().await;
    // One check per host at a time, and w first in the paste: w's held check takes the
    // host's slot, so x's check runs only after w's has ended and its report comes after
    // w's. x's auto start (the engine starting) then shows that w's report was handled.
    h.settings(|s| s.grabber.check_per_host = 1).await;
    let text = format!("https://{GATE_HOST}/wait/w.bin https://{GATE_HOST}/now/x.bin");
    let req = AddLinksRequest { auto_start: true, ..request(&text) };
    h.engine.add_links(req).await.unwrap();
    let snap = h.engine.snapshot().await;
    let w = named(&snap, "w.bin").id;
    h.engine.remove(Selection { packages: vec![], links: vec![w] }, ferrofetch_shared::RemoveMode::ListOnly).await;
    assert_eq!(h.engine.snapshot().await.links.len(), 1);
    let mut rx = h.engine.subscribe();
    gate.open.add_permits(1);
    tokio::time::timeout(WAIT, async {
        while !matches!(rx.recv().await, Ok(EngineEvent::RunStateChanged(RunState::Running))) {}
    })
    .await
    .expect("the check to be handled");
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.links.len(), 1, "{:?}", describe(&snap));
    assert_eq!(in_list(&snap, ListKind::Downloads), ["x.bin"]);
    let _ = &mut h.rx;
}

#[tokio::test]
async fn a_shutdown_during_a_check_leaves_the_link_to_be_checked_at_open() {
    let (h, _gate) = gated().await;
    let url = format!("https://{GATE_HOST}/wait/w.bin");
    h.add(&url).await;
    h.engine.shutdown().await;
    // Opened again, with a plugin that answers: the link is checked, not left checking.
    let gate = Gate::new(1);
    let engine = Engine::open(config(h.data.path(), Registry::with(vec![gate]))).await.unwrap();
    let mut rx = engine.subscribe();
    let snap = until_on(&engine, &mut rx, "checked", |s| s.links.iter().all(|l| l.availability == Availability::Online)).await;
    assert_eq!(snap.links.len(), 1);
    assert_eq!((snap.links[0].url.as_str(), &snap.links[0].state), (url.as_str(), &LinkState::Queued));
    engine.shutdown().await;
}

#[tokio::test]
async fn auto_start_starts_a_ready_package_without_waiting_for_the_others() {
    let (mut h, _gate) = gated().await;
    *_gate.serve_from.lock().unwrap() = Some(format!("http://127.0.0.1:{}", h.server.port()));
    h.settings(|s| s.grabber.check_per_host = 8).await;
    h.file("/now/ready.bin", 2_000, 1);
    // Two packages from one paste; the check of "held" never ends in this test.
    let text = format!("https://{GATE_HOST}/now/ready.bin https://{GATE_HOST}/wait/held.bin");
    let req = AddLinksRequest { auto_start: true, ..request(&text) };
    h.engine.add_links(req).await.unwrap();
    let snap = h
        .until("ready downloaded", |s| s.links.iter().any(|l| l.name == "ready.bin" && l.state == LinkState::Finished))
        .await;
    assert_eq!(in_list(&snap, ListKind::Downloads), ["ready.bin"]);
    let held = named(&snap, "held.bin");
    assert_eq!((held.state.clone(), list_of(&snap, held)), (LinkState::Checking, ListKind::Grabber));
    assert_eq!(std::fs::read(h.folder().join("ready.bin")).unwrap(), pattern_bytes(2_000, 1));
}

/// A paste whose checks a shutdown cut off is finished at the next open exactly as it
/// would have been: rules, grouping, enabled and priority, and auto start.
#[tokio::test]
async fn a_paste_cut_off_by_shutdown_is_placed_at_open_with_its_choices() {
    let (mut h, _gate) = gated().await;
    let ruled = h.data.path().join("ruled").display().to_string();
    let rule = PackagizerRule {
        name: "bins".into(),
        enabled: true,
        when: when(|c| c.extensions = vec!["bin".into()]),
        then: RuleActions {
            save_to: Some(ruled.clone()),
            package_name: Some("ruled".into()),
            priority: Some(Priority::Highest),
            enabled: Some(false),
            ..RuleActions::default()
        },
    };
    h.settings(|s| {
        s.packagizer = vec![rule];
        s.grabber.check_per_host = 8;
    })
    .await;
    // Fully placed before the shutdown, then renamed by the user: never placed again.
    h.add(&format!("https://{GATE_HOST}/now/placed.bin")).await;
    let snap = h.checked(1).await;
    let placed = snap.links[0].id;
    let placed_package = snap.links[0].package_id;
    assert_eq!(package(&snap, ListKind::Grabber, "ruled").id, placed_package);
    h.engine.update_package(ferrofetch_shared::PackagePatch {
        id: placed_package,
        name: Some("kept".into()),
        save_to: None,
        comment: None,
        archive_password: None,
        auto_extract: None,
    })
    .await;
    // Their checks held back, then the engine closes. held.dat is outside the rule and
    // enabled, so its download shows that the engine was started.
    h.file("/wait/held.dat", 1_000, 3);
    let text = format!("https://{GATE_HOST}/wait/held.bin https://{GATE_HOST}/wait/held.dat");
    let req = AddLinksRequest { auto_start: true, ..request(&text) };
    h.engine.add_links(req).await.unwrap();
    let snap = h.engine.snapshot().await;
    assert_eq!(link(&snap, placed).pending_intake, None, "placed before the shutdown");
    let kept = named(&snap, "held.bin").pending_intake.clone().expect("kept until placed");
    assert!(kept.auto_start);
    assert_eq!(named(&snap, "held.dat").pending_intake.as_ref().map(|c| c.paste), Some(kept.paste));
    h.engine.shutdown().await;

    let gate = Gate::new(8);
    *gate.serve_from.lock().unwrap() = Some(format!("http://127.0.0.1:{}", h.server.port()));
    let engine = Engine::open(config(h.data.path(), Registry::with(vec![gate]))).await.unwrap();
    let mut rx = engine.subscribe();
    let snap = until_on(&engine, &mut rx, "held placed and started", |s| {
        s.links.iter().any(|l| l.name == "held.bin" && list_of(s, l) == ListKind::Downloads)
            && s.links.iter().any(|l| l.name == "held.dat" && l.state == LinkState::Finished)
    })
    .await;
    let held = named(&snap, "held.bin");
    let p = snap.packages.iter().find(|p| p.id == held.package_id).unwrap();
    assert_eq!((p.name.as_str(), p.save_to.as_str()), ("ruled", ruled.as_str()));
    assert_eq!((held.enabled, held.priority), (false, Priority::Highest));
    assert_eq!(std::fs::read(h.folder().join("held.dat")).unwrap(), pattern_bytes(1_000, 3));
    let l = link(&snap, placed);
    assert_eq!((l.package_id, list_of(&snap, l)), (placed_package, ListKind::Grabber));
    assert_eq!(package(&snap, ListKind::Grabber, "kept").id, placed_package);
    assert!(snap.links.iter().all(|l| l.pending_intake.is_none()), "{:?}", describe(&snap));
    engine.shutdown().await;

    // Placed for good: another start changes nothing.
    let engine = Engine::open(config(h.data.path(), Registry::with(vec![Gate::new(8)]))).await.unwrap();
    let again = engine.snapshot().await;
    assert!(again.links.iter().all(|l| l.pending_intake.is_none()));
    assert_eq!(again.packages, snap.packages);
    engine.shutdown().await;
}
