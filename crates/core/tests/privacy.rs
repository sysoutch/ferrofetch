//! What must not leak: traffic past a proxy the user switched on, and a login typed
//! inside a link into any text the engine produces.

mod common;

use common::*;
use ferrofetch_shared::{Availability, EngineEvent, LinkState, Notice, ProxyEntry, ProxyKind};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};

/// A proxy entry no client can be built for (a host name cannot hold a blank).
fn unusable_proxy(enabled: bool) -> ProxyEntry {
    ProxyEntry { id: 0, enabled, kind: ProxyKind::Http, host: "not a host".into(), port: 8080, username: None }
}

fn names_the_proxy(text: &str) -> bool {
    text.to_lowercase().contains("proxies")
}

#[tokio::test]
async fn an_enabled_proxy_that_cannot_be_used_fails_downloads_instead_of_going_direct() {
    let mut h = harness().await;
    let url = h.file("/a.bin", 20_000, 1, None);
    // Added, and so checked, before the proxy is set.
    let (_, l) = h.add("p", &[url]).await;
    let before = h.server.requests("/a.bin");
    h.settings(|s| {
        s.general.max_retries = 0;
        s.connection.proxies = vec![unusable_proxy(true)];
    })
    .await;
    assert!(h.engine.snapshot().await.settings.connection.proxies[0].enabled, "what the user switched on stays on");
    h.engine.start().await;
    let snap = h.until("failed", |s| matches!(state_of(s, l[0].id), LinkState::Failed { .. })).await;
    let LinkState::Failed { reason } = state_of(&snap, l[0].id) else { unreachable!() };
    assert!(names_the_proxy(&reason), "{reason}");
    assert_eq!(h.server.requests("/a.bin"), before, "nothing was sent without the proxy");
    assert!(!h.target("a.bin").exists());
    h.engine.shutdown().await;
}

#[tokio::test]
async fn an_enabled_proxy_that_cannot_be_used_fails_checks_instead_of_going_direct() {
    let h = harness().await;
    h.settings(|s| {
        s.grabber.auto_add = false;
        s.connection.proxies = vec![unusable_proxy(true)];
    })
    .await;
    let url = h.file("/a.bin", 20_000, 1, None);
    let mut rx = h.engine.subscribe();
    h.engine.add_links(request("p", &[url])).await.unwrap();
    let warning = next_warning(&mut rx).await;
    assert!(names_the_proxy(&warning), "{warning}");
    let snap = until_on(&h.engine, &mut rx, "the check ended", |s| {
        s.links.iter().all(|l| l.state != LinkState::Checking)
    })
    .await;
    assert_eq!(snap.links[0].availability, Availability::Unknown);
    assert_eq!(h.server.requests("/a.bin"), 0, "nothing was sent without the proxy");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn with_no_proxy_switched_on_downloads_go_direct() {
    let mut h = harness().await;
    // A broken entry that is switched off is not the user's wish to use a proxy.
    h.settings(|s| s.connection.proxies = vec![unusable_proxy(false)]).await;
    let url = h.file("/a.bin", 20_000, 1, None);
    h.add("p", &[url]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("a.bin")).unwrap(), pattern_bytes(20_000, 1));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_usable_proxy_beside_an_unusable_one_is_used() {
    let mut h = harness().await;
    let proxy = TestServer::start_proxy().await;
    let url = h.file("/a.bin", 20_000, 1, None);
    h.add("p", &[url]).await;
    let good = ProxyEntry { host: "127.0.0.1".into(), port: proxy.port(), ..unusable_proxy(true) };
    h.settings(|s| s.connection.proxies = vec![unusable_proxy(true), good]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert!(proxy.requests() >= 1, "the download went through the proxy");
    h.engine.shutdown().await;
}

/// Waits until nothing listens on `port` any more.
async fn until_refused(port: u16) {
    tokio::time::timeout(WAIT, async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the server stopped listening");
}

#[tokio::test]
async fn a_login_typed_in_a_link_reaches_no_failure_reason_and_no_notice() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_retries = 0).await;
    let other = TestServer::start().await;
    let port = other.port();
    let plain = other.add_file("/x.bin", pattern_bytes(1_000, 1), Behaviour::default());
    let typed = plain.replace("http://", "http://alice:s3cret%21@");
    let (_, l) = h.add("p", std::slice::from_ref(&typed)).await;
    assert_eq!(l[0].url, typed, "the link stays as the user typed it");
    // From now on connecting fails, and the HTTP library names the URL in its error.
    drop(other);
    until_refused(port).await;
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let snap = h.until("failed", |s| matches!(state_of(s, l[0].id), LinkState::Failed { .. })).await;
    let LinkState::Failed { reason } = state_of(&snap, l[0].id) else { unreachable!() };
    let failed = wait_for(&mut rx, |e| matches!(e, EngineEvent::Notice(Notice::PackageFailed { .. }))).await;
    let EngineEvent::Notice(Notice::PackageFailed { reason: noticed, .. }) = failed else { unreachable!() };
    for text in [&reason, &noticed] {
        assert!(!text.contains("alice") && !text.contains("s3cret"), "{text}");
    }
    // The reason is still the library's, and still says where it tried to go.
    assert!(reason.contains(&format!("127.0.0.1:{port}")), "{reason}");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_login_typed_in_a_page_link_reaches_no_warning() {
    let h = harness().await;
    h.settings(|s| s.grabber.auto_add = false).await;
    let page = h.server.add_page("/list.html", "<html><body>nothing to download here</body></html>");
    let typed = page.replace("http://", "http://alice:s3cret%21@");
    let mut rx = h.engine.subscribe();
    h.engine.add_links(request("pages", std::slice::from_ref(&typed))).await.unwrap();
    let snap = until_on(&h.engine, &mut rx, "the page checked", |s| {
        s.links.iter().any(|l| l.availability == Availability::WebPage)
    })
    .await;
    assert_eq!(snap.links[0].url, typed, "the link stays as the user typed it");
    h.engine.scan_page(snap.links[0].id).await;
    // No file link on the page: the warning names the page, without the login.
    let warning = next_warning(&mut rx).await;
    assert!(warning.contains("/list.html"), "{warning}");
    assert!(!warning.contains("alice") && !warning.contains("s3cret"), "{warning}");
    h.engine.shutdown().await;
}


/// A file or page at `path` that answers only to alice, as a strict server does: a login
/// sent twice is refused.
fn guarded(server: &TestServer, path: &str, body: Vec<u8>, content_type: &str) -> String {
    let b = Behaviour {
        basic_auth: Some(("alice".into(), "s3cret!".into())),
        content_type: content_type.into(),
        ..Behaviour::default()
    };
    server.add_file(path, body, b).replace("http://", "http://alice:s3cret%21@")
}

/// A login typed into a link wins over one stored for its host, and is sent once.
async fn with_stored_login_for_the_host(h: &Harness) {
    h.engine.set_login("127.0.0.1".into(), "bob".into(), "not-alices".into()).await.unwrap();
}

#[tokio::test]
async fn a_typed_login_beside_a_stored_one_is_sent_once_for_checks_and_downloads() {
    let mut h = harness().await;
    with_stored_login_for_the_host(&h).await;
    let typed = guarded(&h.server, "/x.bin", pattern_bytes(3_000, 4), "application/octet-stream");
    let (_, l) = h.add("p", std::slice::from_ref(&typed)).await;
    assert_eq!((l[0].availability, l[0].size), (Availability::Online, Some(3_000)), "the check got in");
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), pattern_bytes(3_000, 4));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_typed_login_beside_a_stored_one_is_sent_once_for_a_page_scan() {
    let h = harness().await;
    h.settings(|s| s.grabber.auto_add = false).await;
    with_stored_login_for_the_host(&h).await;
    let file = h.file("/a.zip", 100, 1, None);
    let html = format!(r#"<a href="{file}">a</a>"#).into_bytes();
    let page = guarded(&h.server, "/list.html", html, "text/html; charset=utf-8");
    let mut rx = h.engine.subscribe();
    h.engine.add_links(request("pages", std::slice::from_ref(&page))).await.unwrap();
    let snap = until_on(&h.engine, &mut rx, "the page checked", |s| {
        s.links.iter().any(|l| l.availability == Availability::WebPage)
    })
    .await;
    h.engine.scan_page(snap.links[0].id).await;
    until_on(&h.engine, &mut rx, "the file found", |s| s.links.iter().any(|l| l.name == "a.zip")).await;
    h.engine.shutdown().await;
}
