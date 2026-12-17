//! "Scan deeper" end to end against local test servers: how far the walk goes, which
//! hosts it reads, that each page is read once, its limits, stopping it, and what must
//! not leak. Made-up pages and file names only; every wait is on events or state.

mod common;

use common::*;
use ferrofetch_core::fault;
use ferrofetch_shared::{
    Availability, EngineEvent, LinkId, LinkState, ListKind, Notice, ProxyEntry, ProxyKind, Snapshot,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use url::Url;

/// A test server's pages and files, by path.
struct Site<'a> {
    server: &'a TestServer,
    /// How the pages name the server: `127.0.0.1`, or `localhost` for "another site".
    host: &'static str,
}

impl Site<'_> {
    fn url(&self, path: &str) -> String {
        format!("http://{}:{}{path}", self.host, self.server.port())
    }

    /// A page at `path` linking to each of `hrefs`, in that order.
    fn page(&self, path: &str, hrefs: &[String]) -> String {
        self.server.add_page(path, &anchors(hrefs));
        self.url(path)
    }

    /// A page that takes about a second per `bps` bytes to send, counted while in flight.
    fn slow_page(&self, path: &str, hrefs: &[String], bps: u64) -> String {
        let mut html = anchors(hrefs);
        // Padding, so the page takes long enough to send to be seen in flight.
        html.push_str(&format!("<!-- {} -->", "x".repeat(SLOW_PAGE_PADDING)));
        let b = Behaviour { content_type: "text/html; charset=utf-8".into(), throttle_bps: Some(bps), ..Behaviour::default() };
        self.server.add_file(path, html.into_bytes(), b);
        self.url(path)
    }

    fn file(&self, path: &str) -> String {
        self.server.add_file(path, pattern_bytes(100, 1), Behaviour::default());
        self.url(path)
    }
}

/// Bytes added to a slow page.
const SLOW_PAGE_PADDING: usize = 1_000;

fn anchors(hrefs: &[String]) -> String {
    hrefs.iter().map(|h| format!(r#"<a href="{h}">{h}</a> "#)).collect()
}

/// A harness whose found files stay in the Link Grabber.
async fn grabber_harness() -> Harness {
    let h = harness().await;
    h.settings(|s| s.grabber.auto_add = false).await;
    h
}

/// Adds `page`, waits for its check to find a web page, and returns the link.
async fn page_link(h: &Harness, page: &str) -> LinkId {
    let mut rx = h.engine.subscribe();
    h.engine.add_links(request("deep", &[page.to_string()])).await.unwrap();
    let snap = until_on(&h.engine, &mut rx, "the page checked", |s| {
            s.links.iter().any(|l| l.url == page && l.availability == Availability::WebPage && l.state == LinkState::Queued)
        })
        .await;
    snap.links.iter().find(|l| l.url == page).unwrap().id
}

/// The notice that ends a deep scan: its text, and whether it says the scan was complete
/// (`None`: a warning, the scan failed).
async fn scan_end(rx: &mut tokio::sync::broadcast::Receiver<EngineEvent>) -> (String, Option<bool>) {
    let event = wait_for(rx, |e| match e {
        EngineEvent::Notice(Notice::ScanFinished { .. }) => true,
        // Checks of found files have warnings of their own.
        EngineEvent::Notice(Notice::Warning { text }) => !text.starts_with(CHECK_WARNING),
        _ => false,
    })
    .await;
    match event {
        EngineEvent::Notice(Notice::ScanFinished { text, complete }) => (text, Some(complete)),
        EngineEvent::Notice(Notice::Warning { text }) => (text, None),
        _ => unreachable!(),
    }
}

/// How the warning of checks that could not run begins.
const CHECK_WARNING: &str = "The links could not be checked";

/// Every end-of-scan notice already received, without waiting.
fn scan_ends_so_far(rx: &mut tokio::sync::broadcast::Receiver<EngineEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event {
            EngineEvent::Notice(Notice::ScanFinished { text, .. }) => out.push(text),
            EngineEvent::Notice(Notice::Warning { text }) if !text.starts_with(CHECK_WARNING) => out.push(text),
            _ => {}
        }
    }
    out
}

/// Deep-scans the page link `id` and waits for its notice and for every found file's check.
async fn deep_scan(h: &Harness, id: LinkId, depth: u8, other_sites: bool) -> (String, Option<bool>, Snapshot) {
    let mut rx = h.engine.subscribe();
    h.engine.scan_deeper(id, depth, other_sites).await;
    let (text, complete) = scan_end(&mut rx).await;
    let snap = until_checked(h).await;
    (text, complete, snap)
}

/// Once no link is being checked (or scanned) any more.
async fn until_checked(h: &Harness) -> Snapshot {
    let mut rx = h.engine.subscribe();
    until_on(&h.engine, &mut rx, "the found files checked", |s| s.links.iter().all(|l| l.state != LinkState::Checking)).await
}

/// File names in the Link Grabber, in list order.
fn grabbed(snap: &Snapshot) -> Vec<String> {
    snap.packages
        .iter()
        .filter(|p| p.list == ListKind::Grabber)
        .flat_map(|p| p.links.iter().map(|id| link_in(snap, *id).name.clone()))
        .collect()
}

/// A chain of pages, each with one file: index -> l1 -> l2 -> l3 -> l4.
fn chain(site: &Site) -> String {
    let l4 = site.page("/l4.html", &[site.file("/e.zip")]);
    let l3 = site.page("/l3.html", &[site.file("/d.zip"), l4]);
    let l2 = site.page("/l2.html", &[site.file("/c.zip"), l3]);
    let l1 = site.page("/l1.html", &[site.file("/b.zip"), l2]);
    site.page("/index.html", &[site.file("/a.zip"), l1])
}

#[tokio::test]
async fn depth_one_reads_the_linked_pages_but_not_the_pages_below_them() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = chain(&site);
    let id = page_link(&h, &start).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("2 pages read, 2 file links found"), "{text}");
    assert_eq!(grabbed(&snap), ["a.zip", "b.zip"]);
    assert_eq!((h.server.hits("/l1.html"), h.server.hits("/l2.html")), (1, 0));
    // Found files: the page link made way for them in its package, and each was checked.
    assert!(snap.links.iter().all(|l| l.id != id));
    assert!(snap.links.iter().all(|l| l.availability == Availability::Online && l.scan_progress.is_none()));
    let b = snap.links.iter().find(|l| l.name == "b.zip").unwrap();
    assert_eq!(snap.packages.iter().find(|p| p.id == b.package_id).unwrap().name, "deep");
}

#[tokio::test]
async fn depth_two_goes_one_level_further() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = chain(&site);
    let id = page_link(&h, &start).await;
    let (text, _, snap) = deep_scan(&h, id, 2, false).await;
    assert_eq!(grabbed(&snap), ["a.zip", "b.zip", "c.zip"], "{text}");
    assert_eq!((h.server.hits("/l2.html"), h.server.hits("/l3.html")), (1, 0));
}

#[tokio::test]
async fn pages_of_another_site_are_read_only_when_asked() {
    for other_sites in [false, true] {
        let h = grabber_harness().await;
        let other = TestServer::start().await;
        // Another host name for the same machine: another site by the rule.
        let there = Site { server: &other, host: "localhost" };
        let away = there.page("/away.html", &[there.file("/far.zip")]);
        let near = there.file("/near.zip");
        let site = Site { server: &h.server, host: "127.0.0.1" };
        let start = site.page("/index.html", &[site.file("/a.zip"), near, away]);
        let id = page_link(&h, &start).await;
        let (text, complete, snap) = deep_scan(&h, id, 1, other_sites).await;
        assert_eq!(complete, Some(true), "{text}");
        // A file link is collected wherever it points.
        let expected: &[&str] = if other_sites { &["a.zip", "near.zip", "far.zip"] } else { &["a.zip", "near.zip"] };
        assert_eq!(grabbed(&snap), expected);
        assert_eq!(other.hits("/away.html"), u32::from(other_sites));
    }
}

#[tokio::test]
async fn a_cycle_of_pages_ends_and_reads_each_page_once() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let (a, b, c) = (site.url("/a.html"), site.url("/b.html"), site.url("/c.html"));
    site.page("/a.html", &[b.clone(), site.file("/1.zip")]);
    // Back to the given page, to itself, and spelled with a fragment and a slash.
    site.page("/b.html", &[a.clone(), b.clone(), c.clone(), format!("{a}#top")]);
    site.page("/c.html", &[a.clone(), format!("{b}/"), c.clone(), site.file("/3.zip"), site.file("/1.zip")]);
    let id = page_link(&h, &a).await;
    let (text, complete, snap) = deep_scan(&h, id, 3, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("3 pages read, 2 file links found"), "{text}");
    assert_eq!(grabbed(&snap), ["1.zip", "3.zip"]);
    for page in ["/a.html", "/b.html", "/c.html"] {
        assert_eq!(h.server.hits(page), 1, "{page}");
    }
}

#[tokio::test]
async fn the_page_budget_stops_a_wide_tree_and_the_notice_says_so() {
    const BUDGET: usize = 3;
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let pages: Vec<String> =
        (1..=6).map(|i| site.page(&format!("/p{i}.html"), &[site.file(&format!("/f{i}.zip"))])).collect();
    let start = site.page("/index.html", &pages);
    let _budget = fault::deep_scan_page_budget(&Url::parse(&start).unwrap(), BUDGET);
    let id = page_link(&h, &start).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(false), "{text}");
    assert!(text.contains(&format!("limit of {BUDGET} pages")), "{text}");
    assert!(text.contains("3 pages read"), "{text}");
    let read: u32 = (1..=6).map(|i| h.server.hits(&format!("/p{i}.html"))).sum();
    assert_eq!(read, BUDGET as u32 - 1, "the given page counts");
    assert_eq!(grabbed(&snap), ["f1.zip", "f2.zip"]);
}

#[tokio::test]
async fn stopping_a_scan_ends_its_fetches_and_keeps_what_it_found() {
    let h = grabber_harness().await;
    h.settings(|s| {
        s.grabber.check_parallel = 1;
        s.grabber.check_per_host = 1;
    })
    .await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    // Each slow page takes seconds: the stop surely lands while one is being read.
    let slow: Vec<String> = (1..=4).map(|i| site.slow_page(&format!("/s{i}.html"), &[site.file(&format!("/s{i}.zip"))], 100)).collect();
    let mut hrefs = vec![site.file("/a.zip")];
    hrefs.extend(slow);
    let start = site.page("/index.html", &hrefs);
    let id = page_link(&h, &start).await;
    let mut rx = h.engine.subscribe();
    h.engine.scan_deeper(id, 1, false).await;
    let in_flight = |server: &TestServer| (1..=4).map(|i| server.in_flight(&format!("/s{i}.html"))).sum::<u32>();
    let snap = until_polled(&h.engine, "a slow page being read", |_| in_flight(&h.server) == 1).await;
    let progress = link_in(&snap, id).scan_progress.expect("the link shows the scan's progress");
    assert_eq!((progress.pages_read, progress.files_found), (1, 1), "{progress:?}");
    assert!(progress.pages_waiting >= 1, "{progress:?}");
    h.engine.cancel_scan(id).await;
    let (text, complete) = scan_end(&mut rx).await;
    assert_eq!(complete, Some(false));
    assert!(text.contains("stopped before the end"), "{text}");
    let snap = until_checked(&h).await;
    // Kept: the file found, and the page link for another try, no longer scanning.
    assert_eq!(grabbed(&snap), ["index.html", "a.zip"]);
    let page = link_in(&snap, id);
    assert_eq!((page.availability, &page.state, page.scan_progress), (Availability::WebPage, &LinkState::Queued, None));
    let read: u32 = (1..=4).map(|i| h.server.hits(&format!("/s{i}.html"))).sum();
    assert_eq!(read, 1, "no page is fetched after the stop");
    until_polled(&h.engine, "the cut request gone", |_| in_flight(&h.server) == 0).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!((1..=4).map(|i| h.server.hits(&format!("/s{i}.html"))).sum::<u32>(), 1);
}

#[tokio::test]
async fn page_fetches_keep_to_the_checks_limits() {
    // (checks at once, per host): one host, so the smaller of the two holds.
    for (parallel, per_host) in [(2, 8), (8, 2)] {
        let h = grabber_harness().await;
        h.settings(|s| {
            s.grabber.check_parallel = parallel;
            s.grabber.check_per_host = per_host;
        })
        .await;
        let site = Site { server: &h.server, host: "127.0.0.1" };
        let pages: Vec<String> = (1..=6).map(|i| site.slow_page(&format!("/w{i}.html"), &[], 4_000)).collect();
        let start = site.page("/index.html", &pages);
        let id = page_link(&h, &start).await;
        let (text, complete, _) = deep_scan(&h, id, 1, false).await;
        // No file on these pages: the page scan's warning.
        assert_eq!(complete, None, "{text}");
        assert!(text.contains("7 pages read"), "{text}");
        assert_eq!(h.server.max_parallel_total(), 2, "at most two pages at once, and they do overlap");
    }
}

/// A proxy entry no client can be built for (a host name cannot hold a blank).
fn unusable_proxy() -> ProxyEntry {
    ProxyEntry { id: 0, enabled: true, kind: ProxyKind::Http, host: "not a host".into(), port: 8080, username: None }
}

#[tokio::test]
async fn a_proxy_that_cannot_be_used_fails_the_scan_without_a_direct_request() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = chain(&site);
    // Checked before the proxy is switched on.
    let id = page_link(&h, &start).await;
    h.settings(|s| s.connection.proxies = vec![unusable_proxy()]).await;
    let before = h.server.requests("/index.html");
    let (text, complete, snap) = deep_scan(&h, id, 3, false).await;
    assert_eq!(complete, None, "a failure: {text}");
    assert!(text.to_lowercase().contains("prox"), "{text}");
    assert_eq!(h.server.requests("/index.html"), before, "nothing was sent without the proxy");
    assert_eq!(h.server.hits("/l1.html"), 0);
    let page = link_in(&snap, id);
    assert_eq!((page.availability, &page.state, page.scan_progress), (Availability::WebPage, &LinkState::Queued, None));
}

#[tokio::test]
async fn a_login_typed_in_the_page_link_reaches_no_notice() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    // One linked page cannot be read: the notice counts it.
    let start = site.page("/index.html", &[site.file("/a.zip"), site.url("/gone.html")]);
    let typed = start.replace("http://", "http://alice:s3cret%21@");
    let id = page_link(&h, &typed).await;
    let (text, complete, _) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(false), "{text}");
    assert!(text.contains("1 page could not be read"), "{text}");
    assert!(text.contains("/index.html"), "{text}");
    assert!(!text.contains("alice") && !text.contains("s3cret"), "{text}");

    // A scan that fails names the page without the login too.
    let lost = site.page("/lost.html", &[]).replace("http://", "http://alice:s3cret%21@");
    let lost_id = page_link(&h, &lost).await;
    h.server.remove("/lost.html");
    let (text, complete, _) = deep_scan(&h, lost_id, 1, false).await;
    assert_eq!(complete, None, "a failure: {text}");
    assert!(text.contains("/lost.html") && text.contains("could not be read"), "{text}");
    assert!(!text.contains("alice") && !text.contains("s3cret"), "{text}");
}

#[tokio::test]
async fn a_linked_page_that_answers_with_a_file_is_neither_followed_nor_collected() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    // No file extension, so a candidate page; it answers with a file.
    h.server.add_file("/get", pattern_bytes(5_000, 2), Behaviour::default());
    let start = site.page("/index.html", &[site.url("/get"), site.file("/a.zip")]);
    let id = page_link(&h, &start).await;
    let (text, complete, snap) = deep_scan(&h, id, 2, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("1 page read, 1 file link found"), "{text}");
    assert_eq!(grabbed(&snap), ["a.zip"]);
    assert_eq!(h.server.hits("/get"), 1, "asked once, then left");
}


/// Slow pages `/{prefix}{i}.html`, each linking to a file `/{prefix}{i}.zip`.
fn slow_pages(site: &Site, prefix: &str, count: usize, bps: u64) -> Vec<String> {
    (1..=count)
        .map(|i| site.slow_page(&format!("/{prefix}{i}.html"), &[site.file(&format!("/{prefix}{i}.zip"))], bps))
        .collect()
}

fn hits_of(server: &TestServer, prefix: &str, count: usize) -> u32 {
    (1..=count).map(|i| server.hits(&format!("/{prefix}{i}.html"))).sum()
}

fn in_flight_of(server: &TestServer, prefix: &str, count: usize) -> u32 {
    (1..=count).map(|i| server.in_flight(&format!("/{prefix}{i}.html"))).sum()
}

#[tokio::test]
async fn a_proxy_switched_on_mid_scan_ends_it_before_another_page_goes_out() {
    let h = grabber_harness().await;
    h.settings(|s| {
        s.grabber.check_parallel = 1;
        s.grabber.check_per_host = 1;
    })
    .await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &slow_pages(&site, "s", 4, 1_000));
    let id = page_link(&h, &start).await;
    let mut rx = h.engine.subscribe();
    h.engine.scan_deeper(id, 1, false).await;
    until_polled(&h.engine, "a slow page being read", |_| in_flight_of(&h.server, "s", 4) == 1).await;
    h.settings(|s| s.connection.proxies = vec![unusable_proxy()]).await;
    let (text, complete) = scan_end(&mut rx).await;
    assert_eq!(complete, Some(false), "{text}");
    assert!(text.to_lowercase().contains("prox"), "{text}");
    let snap = until_checked(&h).await;
    assert_eq!(hits_of(&h.server, "s", 4), 1, "only the page already being read went out");
    // What was found stays, and so does the page link, as after a stop.
    assert!(grabbed(&snap).contains(&"index.html".to_string()));
}

#[tokio::test]
async fn lowering_the_checks_limits_mid_scan_holds_for_page_fetches_and_checks() {
    const PAGES: usize = 12;
    let h = grabber_harness().await;
    h.settings(|s| {
        s.grabber.check_parallel = 4;
        s.grabber.check_per_host = 4;
    })
    .await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    // Files whose checks are GETs (HEAD refused), so they count as in flight too.
    let get_checked = Behaviour { head_allowed: false, throttle_bps: Some(2_000), ..Behaviour::default() };
    let pages: Vec<String> = (1..=PAGES)
        .map(|i| {
            h.server.add_file(&format!("/g{i}.zip"), pattern_bytes(500, 3), get_checked.clone());
            site.slow_page(&format!("/w{i}.html"), &[site.url(&format!("/g{i}.zip"))], 4_000)
        })
        .collect();
    let start = site.page("/index.html", &pages);
    let id = page_link(&h, &start).await;
    let mut rx = h.engine.subscribe();
    h.engine.scan_deeper(id, 1, false).await;
    until_polled(&h.engine, "several pages being read", |_| h.server.in_flight_total() >= 3).await;
    h.settings(|s| {
        s.grabber.check_parallel = 1;
        s.grabber.check_per_host = 1;
    })
    .await;
    // Once what ran at the change has ended, one request at a time.
    until_polled(&h.engine, "the earlier fetches ended", |_| h.server.in_flight_total() <= 1).await;
    h.server.reset_max_parallel_total();
    let (text, complete) = scan_end(&mut rx).await;
    assert_eq!(complete, Some(true), "{text}");
    until_checked(&h).await;
    assert_eq!(h.server.max_parallel_total(), 1, "page fetches and checks together");
    assert_eq!(hits_of(&h.server, "w", PAGES), PAGES as u32);
}

#[tokio::test]
async fn a_same_site_link_that_redirects_to_another_site_is_read_only_when_asked() {
    for other_sites in [false, true] {
        let h = grabber_harness().await;
        let other = TestServer::start().await;
        let there = Site { server: &other, host: "localhost" };
        let away = there.page("/away.html", &[there.file("/far.zip")]);
        let site = Site { server: &h.server, host: "127.0.0.1" };
        h.server.add_redirect("/hop", &away);
        // The start page is on 127.0.0.1, so local addresses (`localhost`) may be read.
        let start = site.page("/index.html", &[site.file("/a.zip"), site.url("/hop")]);
        let id = page_link(&h, &start).await;
        let (text, complete, snap) = deep_scan(&h, id, 1, other_sites).await;
        assert_eq!(complete, Some(true), "{text}");
        assert_eq!(h.server.hits("/hop"), 1);
        assert_eq!(other.hits("/away.html"), u32::from(other_sites), "{text}");
        if other_sites {
            assert_eq!(grabbed(&snap), ["a.zip", "far.zip"]);
        } else {
            assert_eq!(grabbed(&snap), ["a.zip"]);
            assert!(text.contains("1 page skipped"), "{text}");
        }
    }
}

#[tokio::test]
async fn a_scan_that_finds_no_file_warns_like_a_page_scan() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &[site.page("/empty.html", &[])]);
    let id = page_link(&h, &start).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, None, "a warning: {text}");
    assert!(text.contains("No file links were found") && text.contains("2 pages read"), "{text}");
    assert_eq!(grabbed(&snap), ["index.html"], "the page stays");
}

#[tokio::test]
async fn a_start_page_that_is_no_longer_html_fails_the_scan() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &[site.file("/a.zip")]);
    let id = page_link(&h, &start).await;
    h.server.add_file("/index.html", pattern_bytes(100, 1), Behaviour::default());
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, None, "a failure: {text}");
    assert!(text.contains("could not be read") && text.contains("not a web page"), "{text}");
    assert_eq!(grabbed(&snap), ["index.html"]);
}

#[tokio::test]
async fn a_second_deep_scan_of_the_same_page_replaces_the_first() {
    let h = grabber_harness().await;
    h.settings(|s| {
        s.grabber.check_parallel = 1;
        s.grabber.check_per_host = 1;
    })
    .await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &slow_pages(&site, "s", 2, 2_000));
    let id = page_link(&h, &start).await;
    let mut all = h.engine.subscribe();
    let mut rx = h.engine.subscribe();
    h.engine.scan_deeper(id, 1, false).await;
    until_polled(&h.engine, "a slow page being read", |_| in_flight_of(&h.server, "s", 2) == 1).await;
    h.engine.scan_deeper(id, 1, false).await;
    let (text, complete) = scan_end(&mut rx).await;
    assert_eq!(complete, Some(true), "{text}");
    until_checked(&h).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(scan_ends_so_far(&mut all).len(), 1, "one notice for the two scans");
}

#[tokio::test]
async fn removing_the_page_link_mid_scan_ends_its_fetches_without_a_notice() {
    let h = grabber_harness().await;
    h.settings(|s| {
        s.grabber.check_parallel = 1;
        s.grabber.check_per_host = 1;
    })
    .await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &slow_pages(&site, "s", 4, 100));
    let id = page_link(&h, &start).await;
    let mut all = h.engine.subscribe();
    h.engine.scan_deeper(id, 1, false).await;
    until_polled(&h.engine, "a slow page being read", |_| in_flight_of(&h.server, "s", 4) == 1).await;
    let sel = ferrofetch_shared::Selection { packages: vec![], links: vec![id] };
    h.engine.remove(sel, ferrofetch_shared::RemoveMode::ListOnly).await;
    until_polled(&h.engine, "the cut request gone", |_| in_flight_of(&h.server, "s", 4) == 0).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(hits_of(&h.server, "s", 4), 1, "no page after the removal");
    assert!(scan_ends_so_far(&mut all).is_empty(), "no notice for a link that is gone");
}

#[tokio::test]
async fn the_depth_is_taken_as_one_to_three() {
    for (asked, read_l1, read_l3, read_l4) in [(0u8, 1, 0, 0), (9, 1, 1, 0)] {
        let h = grabber_harness().await;
        let site = Site { server: &h.server, host: "127.0.0.1" };
        let start = chain(&site);
        let id = page_link(&h, &start).await;
        let (text, _, _) = deep_scan(&h, id, asked, false).await;
        let read = (h.server.hits("/l1.html"), h.server.hits("/l3.html"), h.server.hits("/l4.html"));
        assert_eq!(read, (read_l1, read_l3, read_l4), "depth {asked}: {text}");
    }
}

#[tokio::test]
async fn a_page_on_a_video_site_is_skipped_without_running_the_tool() {
    let h = grabber_harness().await;
    let other = TestServer::start().await;
    let log = h.data.path().join("tool.log");
    let tool = std::path::PathBuf::from(env!("CARGO_BIN_EXE_ferrofetch-faketool"));
    h.settings(|s| {
        s.video.enabled = true;
        s.video.tool_path = tool.display().to_string();
        s.video.hosts = vec!["localhost".into()];
    })
    .await;
    other.add_page("/watch", "<p>a video</p>");
    let watch = format!("http://localhost:{}/watch?log={}", other.port(), log.display());
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = site.page("/index.html", &[site.file("/a.zip"), watch]);
    let id = page_link(&h, &start).await;
    let (text, complete, _) = deep_scan(&h, id, 1, true).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("1 page skipped"), "{text}");
    assert_eq!(other.requests("/watch"), 0);
    assert!(!log.exists(), "the tool was never run");
}


#[tokio::test]
async fn a_start_page_that_redirects_to_its_folder_spelling_is_read() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    // As web servers answer a folder asked for without its slash.
    site.page("/dir/", &[site.file("/a.zip")]);
    h.server.add_redirect("/dir", &site.url("/dir/"));
    let id = page_link(&h, &site.url("/dir")).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("1 page read, 1 file link found"), "{text}");
    assert_eq!(grabbed(&snap), ["a.zip"]);
    assert_eq!(h.server.hits("/dir/"), 1);
}

#[tokio::test]
async fn a_linked_page_that_redirects_to_its_folder_spelling_is_read_once() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    site.page("/sub/", &[site.file("/b.zip")]);
    h.server.add_redirect("/sub", &site.url("/sub/"));
    // Linked in both spellings: one page.
    let start = site.page("/index.html", &[site.url("/sub"), site.url("/sub/")]);
    let id = page_link(&h, &start).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert!(text.contains("2 pages read, 1 file link found"), "{text}");
    assert_eq!(grabbed(&snap), ["b.zip"]);
    assert_eq!((h.server.hits("/sub"), h.server.hits("/sub/")), (1, 1));
}

#[tokio::test]
async fn where_the_start_page_lands_becomes_the_site() {
    let h = grabber_harness().await;
    let other = TestServer::start().await;
    let there = Site { server: &other, host: "localhost" };
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let back = site.page("/back.html", &[site.file("/back.zip")]);
    let next = there.page("/next.html", &[there.file("/n.zip")]);
    let land = there.page("/land.html", &[there.file("/l.zip"), next, back]);
    h.server.add_redirect("/start", &land);
    let id = page_link(&h, &site.url("/start")).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert_eq!((other.hits("/land.html"), other.hits("/next.html")), (1, 1), "{text}");
    assert_eq!(h.server.hits("/back.html"), 0, "the first host is another site now");
    assert!(text.contains("1 page skipped"), "{text}");
    assert_eq!(grabbed(&snap), ["l.zip", "n.zip"]);
}

/// A page on the test server that answers only to alice.
fn guarded_page(site: &Site, path: &str, hrefs: &[String]) -> String {
    let b = Behaviour {
        content_type: "text/html; charset=utf-8".into(),
        basic_auth: Some(("alice".into(), "s3cret!".into())),
        ..Behaviour::default()
    };
    site.server.add_file(path, anchors(hrefs).into_bytes(), b);
    site.url(path)
}

fn with_login(url: &str) -> String {
    url.replace("http://", "http://alice:s3cret%21@")
}

#[tokio::test]
async fn a_login_typed_in_the_start_link_follows_it_on_the_same_host_only() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let secret = guarded_page(&site, "/secret.html", &[site.file("/a.zip")]);
    h.server.add_redirect("/go", &secret);
    let id = page_link(&h, &with_login(&site.url("/go"))).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert_eq!(grabbed(&snap), ["a.zip"]);

    // Another host never sees it.
    let other = TestServer::start().await;
    let there = Site { server: &other, host: "localhost" };
    let open = there.page("/open.html", &[there.file("/o.zip")]);
    h.server.add_redirect("/away", &open);
    let id = page_link(&h, &with_login(&site.url("/away"))).await;
    let (text, complete, _) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert_eq!(other.hits("/open.html"), 1);
    assert_eq!(other.authorized_requests("/open.html"), 0);
}


#[tokio::test]
async fn a_guarded_start_page_and_its_guarded_pages_are_read_with_the_typed_login_once() {
    let h = grabber_harness().await;
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let inner = guarded_page(&site, "/inner.html", &[site.file("/b.zip")]);
    let start = guarded_page(&site, "/guarded.html", &[site.file("/a.zip"), inner]);
    let id = page_link(&h, &with_login(&start)).await;
    let (text, complete, snap) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert_eq!(grabbed(&snap), ["a.zip", "b.zip"]);
    assert_eq!((h.server.hits("/guarded.html"), h.server.hits("/inner.html")), (1, 1));
}

#[tokio::test]
async fn a_typed_login_is_not_sent_to_another_port_of_the_same_host() {
    let h = grabber_harness().await;
    let other = TestServer::start().await;
    // The same host name, another port: the same site, another origin.
    let there = Site { server: &other, host: "127.0.0.1" };
    let elsewhere = there.page("/other.html", &[there.file("/o.zip")]);
    let site = Site { server: &h.server, host: "127.0.0.1" };
    let start = guarded_page(&site, "/guarded.html", &[elsewhere]);
    let id = page_link(&h, &with_login(&start)).await;
    let (text, complete, _) = deep_scan(&h, id, 1, false).await;
    assert_eq!(complete, Some(true), "{text}");
    assert_eq!(other.hits("/other.html"), 1);
    assert_eq!(other.authorized_requests("/other.html"), 0);
}
