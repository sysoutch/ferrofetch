//! Finding links in text, the built-in direct-HTTP plugin against the local test server,
//! the plugin registry and the link checker's limits.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ferrofetch_core::links::{find_urls, normalize_for_dedupe, Checker};
use ferrofetch_core::plugins::{
    CheckResult, DirectHttp, HostPlugin, HostRules, PluginContext, PluginError, Registry,
    Resolved, MAX_PAGE_BYTES,
};
use ferrofetch_shared::{Availability, Checksum, ChecksumKind};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use url::Url;

/// The fallback must not download the file: this is the brief's ceiling for a check.
const CHECK_BYTES_CEILING: u64 = 64 * 1024;

/// Longest any single wait may take before the test fails.
const WAIT: Duration = Duration::from_secs(10);

/// How often `wait_until` looks at server state, which sends no events.
const POLL: Duration = Duration::from_millis(5);

/// Waits until `cond` holds; fails after `WAIT`.
async fn wait_until(what: &str, cond: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !cond() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn strs(urls: &[Url]) -> Vec<String> {
    urls.iter().map(|u| u.to_string()).collect()
}

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn cx() -> PluginContext {
    PluginContext { client: reqwest::Client::new(), basic_auth: None, download: None }
}

// ---------------------------------------------------------------- finding links

#[test]
fn finds_urls_in_free_text() {
    let found = find_urls("see https://a.example/x.zip, and (http://b.example/y.rar).");
    assert_eq!(strs(&found), ["https://a.example/x.zip", "http://b.example/y.rar"]);
}

#[test]
fn trims_trailing_punctuation_and_quotes() {
    let text = "'https://a.example/1.zip'; \"https://a.example/2.zip\"? [https://a.example/3.zip] \
                {https://a.example/4.zip} <https://a.example/5.zip>";
    assert_eq!(
        strs(&find_urls(text)),
        [
            "https://a.example/1.zip",
            "https://a.example/2.zip",
            "https://a.example/3.zip",
            "https://a.example/4.zip",
            "https://a.example/5.zip",
        ]
    );
}

#[test]
fn balanced_parenthesis_inside_url_is_kept() {
    let text = "(see https://en.example.org/wiki/Foo_(bar)) and https://x.example/a(b)c.";
    assert_eq!(
        strs(&find_urls(text)),
        ["https://en.example.org/wiki/Foo_(bar)", "https://x.example/a(b)c"]
    );
}

#[test]
fn www_host_gets_https() {
    let found = find_urls("grab www.example.com/files/a.zip now, or WWW.other.example.");
    assert_eq!(strs(&found), ["https://www.example.com/files/a.zip", "https://www.other.example/"]);
}

#[test]
fn scheme_is_case_insensitive_and_ftp_is_found() {
    let found = find_urls("HTTPS://A.example/x.zip Http://b.example/y ftp://files.example/z.iso");
    assert_eq!(
        strs(&found),
        ["https://a.example/x.zip", "http://b.example/y", "ftp://files.example/z.iso"]
    );
}

#[test]
fn other_schemes_and_plain_words_are_not_links() {
    assert!(find_urls("mailto:a@b.example javascript:alert(1) file:///c:/x http:// www. nothing").is_empty());
    // A scheme glued to a word is not a link start ("xhttp://").
    assert!(find_urls("xhttp://a.example/").is_empty());
}

#[test]
fn urls_in_markup_and_lines() {
    let text = "<a href=\"https://a.example/1.zip\">one</a>\nhttps://a.example/2.zip\r\nhttps://a.example/3.zip\t";
    assert_eq!(
        strs(&find_urls(text)),
        ["https://a.example/1.zip", "https://a.example/2.zip", "https://a.example/3.zip"]
    );
}

#[test]
fn userinfo_ipv6_idn_and_percent_hosts() {
    let found = find_urls(
        "http://user:pw@h.example/f http://[::1]:8080/a.zip https://bücher.example/b \
         https://%62ad.example/c",
    );
    assert_eq!(
        strs(&found),
        [
            "http://user:pw@h.example/f",
            "http://[::1]:8080/a.zip",
            "https://xn--bcher-kva.example/b",
            "https://bad.example/c",
        ]
    );
}

#[test]
fn dedupe_ignores_case_fragment_and_default_port() {
    let a = url("HTTP://Example.COM:80/a.zip#sha1=00");
    let b = url("http://example.com/a.zip");
    assert_eq!(normalize_for_dedupe(&a), normalize_for_dedupe(&b));
    let s = url("https://example.com:443/x");
    assert_eq!(normalize_for_dedupe(&s), normalize_for_dedupe(&url("https://EXAMPLE.com/x")));
    // The path is case-sensitive on most servers, and other ports are other servers.
    assert_ne!(normalize_for_dedupe(&b), normalize_for_dedupe(&url("http://example.com/A.zip")));
    assert_ne!(normalize_for_dedupe(&b), normalize_for_dedupe(&url("http://example.com:81/a.zip")));
    // In text, the first spelling wins.
    let found = find_urls("http://Example.com:80/a.zip#first then http://example.com/a.zip#second");
    assert_eq!(strs(&found), ["http://example.com/a.zip#first"]);
}

#[test]
fn thousands_of_urls_and_long_input() {
    let text: String = (0..5_000).map(|i| format!("https://h{}.example/f{i}.zip\n", i % 7)).collect();
    let found = find_urls(&text);
    assert_eq!(found.len(), 5_000);
    assert_eq!(found[4_999].as_str(), "https://h1.example/f4999.zip");
    // Repeated a thousand times, still one.
    let same = "https://a.example/x.zip ".repeat(1_000);
    assert_eq!(find_urls(&same).len(), 1);
    // A megabyte without a link is handled and yields nothing.
    assert!(find_urls(&"x".repeat(1024 * 1024)).is_empty());
}

// ---------------------------------------------------------------- registry

#[test]
fn registry_has_no_plugin_for_ftp() {
    let r = Registry::with_builtin();
    assert!(r.find(&url("ftp://h/f")).is_none());
    assert_eq!(r.find(&url("http://h/f")).unwrap().id(), "direct-http");
    assert_eq!(r.find(&url("https://h/f")).unwrap().id(), "direct-http");
}

#[test]
fn first_plugin_that_handles_wins() {
    let special: Arc<dyn HostPlugin> = Arc::new(Scripted::new("special.example"));
    let r = Registry::with(vec![special, Arc::new(DirectHttp)]);
    assert_eq!(r.find(&url("https://special.example/f")).unwrap().id(), "scripted");
    assert_eq!(r.find(&url("https://other.example/f")).unwrap().id(), "direct-http");
}

#[test]
fn plugin_data_is_plain_serialisable() {
    let check = CheckResult {
        name: "a.zip".into(),
        size: Some(3),
        availability: Availability::Online,
        resumable: Some(true),
        checksum: Some(Checksum { kind: ChecksumKind::Md5, hex: "00".repeat(16) }),
    };
    let json = serde_json::to_string(&check).unwrap();
    assert_eq!(serde_json::from_str::<CheckResult>(&json).unwrap(), check);
    let rules = HostRules { max_chunks: Some(2), max_downloads: None, resumable: Some(false) };
    let json = serde_json::to_string(&rules).unwrap();
    assert_eq!(serde_json::from_str::<HostRules>(&json).unwrap(), rules);
    let wait = Resolved::Wait { seconds: 5 };
    assert_eq!(serde_json::from_str::<Resolved>(&serde_json::to_string(&wait).unwrap()).unwrap(), wait);
    let e = PluginError::Http(503);
    assert_eq!(serde_json::from_str::<PluginError>(&serde_json::to_string(&e).unwrap()).unwrap(), e);
}

// ---------------------------------------------------------------- direct HTTP: check

#[tokio::test]
async fn check_uses_head() {
    let server = TestServer::start().await;
    let b = Behaviour {
        content_disposition: Some("attachment; filename=\"named.zip\"".into()),
        ..Behaviour::default()
    };
    let u = server.add_file("/f.bin", pattern_bytes(5_000, 1), b);
    let got = DirectHttp.check(&cx(), &url(&u)).await.unwrap();
    assert_eq!(got.name, "named.zip");
    assert_eq!(got.size, Some(5_000));
    assert_eq!(got.availability, Availability::Online);
    assert_eq!(got.resumable, Some(true));
    assert_eq!(got.checksum, None);
    // `hits` counts GETs only: the answer came from HEAD alone.
    assert_eq!(server.hits("/f.bin"), 0);
}

#[tokio::test]
async fn check_falls_back_when_head_refused() {
    let server = TestServer::start().await;
    let b = Behaviour {
        head_allowed: false,
        content_disposition: Some("attachment; filename=\"named.zip\"".into()),
        ..Behaviour::default()
    };
    let u = server.add_file("/f.bin", pattern_bytes(4 * 1024 * 1024, 2), b);
    let got = DirectHttp.check(&cx(), &url(&u)).await.unwrap();
    assert_eq!(got.name, "named.zip");
    assert_eq!(got.size, Some(4 * 1024 * 1024));
    assert_eq!(got.availability, Availability::Online);
    assert_eq!(got.resumable, Some(true));
    assert_eq!(server.hits("/f.bin"), 1);
    assert!(server.bytes_served("/f.bin") < CHECK_BYTES_CEILING, "{}", server.bytes_served("/f.bin"));
}

#[tokio::test]
async fn check_fallback_without_ranges_reads_no_body() {
    let server = TestServer::start().await;
    // The ranged GET gets a plain 200 with the whole body; at 100 kB/s that body would
    // take 40 s, far beyond `WAIT`, so a check that read it could not pass.
    let b = Behaviour {
        head_allowed: false,
        ignore_range: true,
        throttle_bps: Some(100_000),
        ..Behaviour::default()
    };
    let u = server.add_file("/big.bin", pattern_bytes(4 * 1024 * 1024, 3), b);
    let got = tokio::time::timeout(WAIT, DirectHttp.check(&cx(), &url(&u)))
        .await
        .expect("the check returns without reading the body")
        .unwrap();
    assert_eq!(got.name, "big.bin");
    assert_eq!(got.size, Some(4 * 1024 * 1024));
    assert_eq!(got.resumable, Some(false));
    assert_eq!(got.availability, Availability::Online);
    // The check dropped the connection: the server sees the response end long before
    // the body could have been sent, and by then it had sent only what it queued first.
    wait_until("the response to end", || server.in_flight("/big.bin") == 0).await;
    assert!(server.bytes_served("/big.bin") < CHECK_BYTES_CEILING, "{}", server.bytes_served("/big.bin"));
}

#[tokio::test]
async fn check_404_is_offline() {
    let server = TestServer::start().await;
    let u = format!("http://127.0.0.1:{}/missing/gone.zip", server.port());
    let got = DirectHttp.check(&cx(), &url(&u)).await.unwrap();
    assert_eq!(got.availability, Availability::Offline);
    assert_eq!(got.name, "gone.zip");
    assert_eq!(got.size, None);
}

#[tokio::test]
async fn check_html_is_web_page() {
    let server = TestServer::start().await;
    let b = Behaviour { content_type: "text/html".into(), ..Behaviour::default() };
    let u = server.add_file("/index", b"<html></html>".to_vec(), b);
    assert_eq!(DirectHttp.check(&cx(), &url(&u)).await.unwrap().availability, Availability::WebPage);
    let page = server.add_page("/page.html", "<html><body>hi</body></html>");
    assert_eq!(DirectHttp.check(&cx(), &url(&page)).await.unwrap().availability, Availability::WebPage);
    let b = Behaviour { content_type: "Application/XHTML+xml".into(), ..Behaviour::default() };
    let u = server.add_file("/x", b"<html/>".to_vec(), b);
    assert_eq!(DirectHttp.check(&cx(), &url(&u)).await.unwrap().availability, Availability::WebPage);
}

#[tokio::test]
async fn check_other_errors_are_unknown_not_failures() {
    let server = TestServer::start().await;
    let b = Behaviour { basic_auth: Some(("u".into(), "p".into())), ..Behaviour::default() };
    let u = server.add_file("/secret.zip", pattern_bytes(100, 4), b);
    let got = DirectHttp.check(&cx(), &url(&u)).await.unwrap();
    assert_eq!(got.availability, Availability::Unknown);
    assert_eq!(got.name, "secret.zip");
    // With the login it is online.
    let with_login = PluginContext { client: reqwest::Client::new(), basic_auth: Some(("u".into(), "p".into())), download: None };
    let got = DirectHttp.check(&with_login, &url(&u)).await.unwrap();
    assert_eq!((got.availability, got.size), (Availability::Online, Some(100)));
    // Nothing listens on the port.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let got = DirectHttp.check(&cx(), &url(&format!("http://127.0.0.1:{port}/d/x.rar"))).await.unwrap();
    assert_eq!((got.availability, got.name.as_str()), (Availability::Unknown, "x.rar"));
}

#[tokio::test]
async fn checksum_read_from_fragment() {
    let server = TestServer::start().await;
    let u = server.add_file("/c.bin", pattern_bytes(10, 5), Behaviour::default());
    let md5 = "0123456789abcdef0123456789ABCDEF";
    let got = DirectHttp.check(&cx(), &url(&format!("{u}#md5={md5}"))).await.unwrap();
    assert_eq!(got.checksum, Some(Checksum { kind: ChecksumKind::Md5, hex: md5.to_lowercase() }));
    assert_eq!(got.name, "c.bin");
}

// ---------------------------------------------------------------- direct HTTP: crawl and resolve

#[tokio::test]
async fn crawl_finds_file_links_in_page() {
    let server = TestServer::start().await;
    let html = r#"<html><body>
        <a href="a.zip">a</a>
        <a href="/rel/b.rar">b</a>
        <a href="page.html">page</a>
        <a href="mailto:someone@example.com">mail</a>
        <a href="a.zip">again</a>
        <a href="ftp://h.example/c.zip">ftp</a>
        <a href="get?id=7" download>download attribute</a>
        <a href="MOVIE.MKV#frag">upper case</a>
        <a href="archive.part1.r00">numbered</a>
        <a>no href</a>
    </body></html>"#;
    let page = server.add_page("/dir/index.html", html);
    let base = format!("http://127.0.0.1:{}", server.port());
    let found = DirectHttp.crawl(&cx(), &url(&page)).await.unwrap();
    assert_eq!(
        strs(&found),
        [
            format!("{base}/dir/a.zip"),
            format!("{base}/rel/b.rar"),
            format!("{base}/dir/get?id=7"),
            format!("{base}/dir/MOVIE.MKV#frag"),
            format!("{base}/dir/archive.part1.r00"),
        ]
    );
}

#[tokio::test]
async fn crawl_honours_base_href() {
    let server = TestServer::start().await;
    let html = r#"<html><head><base href="https://files.example/mirror/"></head><body>
        <a href="x.7z">x</a><a href="/top.iso">top</a><a href="https://cdn.example/y.mp4">y</a>
    </body></html>"#;
    let page = server.add_page("/p.html", html);
    let found = DirectHttp.crawl(&cx(), &url(&page)).await.unwrap();
    assert_eq!(
        strs(&found),
        ["https://files.example/mirror/x.7z", "https://files.example/top.iso", "https://cdn.example/y.mp4"]
    );
}

#[tokio::test]
async fn crawl_stops_reading_a_huge_page() {
    let server = TestServer::start().await;
    let mut html = String::from("<html><body><a href=\"first.zip\">1</a>");
    while html.len() < MAX_PAGE_BYTES + 1024 * 1024 {
        html.push_str("<p>filler filler filler filler filler filler filler filler</p>\n");
    }
    html.push_str("<a href=\"beyond.zip\">past the limit</a></body></html>");
    let page = server.add_page("/huge.html", &html);
    let found = DirectHttp.crawl(&cx(), &url(&page)).await.unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].as_str().ends_with("/first.zip"));
}

#[tokio::test]
async fn crawl_of_missing_page_is_an_error() {
    let server = TestServer::start().await;
    let u = format!("http://127.0.0.1:{}/nope.html", server.port());
    assert_eq!(DirectHttp.crawl(&cx(), &url(&u)).await, Err(PluginError::Http(404)));
}

#[tokio::test]
async fn direct_resolve_is_ready_with_same_url() {
    let u = url("https://a.example/f.zip#md5=00");
    let got = DirectHttp.resolve(&cx(), &u, None).await.unwrap();
    let Resolved::Ready(target) = got else { panic!("expected Ready, got {got:?}") };
    assert_eq!(target.url, u);
    assert!(target.headers.is_empty() && target.cookies.is_empty());
    assert_eq!(DirectHttp.rules("a.example"), HostRules::default());
}

// ---------------------------------------------------------------- checker

/// Counts the checks running at once per host, each holding for a moment, so a limit
/// that is not enforced shows as overlap.
struct Scripted {
    only_host: &'static str,
    running: Mutex<HashMap<String, usize>>,
    peak: Mutex<HashMap<String, usize>>,
    peak_total: Mutex<(usize, usize)>,
    /// Host of every check, in the order they started.
    starts: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(only_host: &'static str) -> Scripted {
        Scripted {
            only_host,
            running: Mutex::default(),
            peak: Mutex::default(),
            peak_total: Mutex::default(),
            starts: Mutex::default(),
        }
    }
    fn peak(&self, host: &str) -> usize {
        self.peak.lock().unwrap().get(host).copied().unwrap_or(0)
    }
    fn peak_total(&self) -> usize {
        self.peak_total.lock().unwrap().1
    }
    fn starts(&self) -> Vec<String> {
        self.starts.lock().unwrap().clone()
    }
}

/// How long each scripted check holds its slot.
const HOLD: Duration = Duration::from_millis(100);

#[async_trait]
impl HostPlugin for Scripted {
    fn id(&self) -> &'static str {
        "scripted"
    }
    fn handles(&self, url: &Url) -> bool {
        self.only_host.is_empty() || url.host_str() == Some(self.only_host)
    }
    fn rules(&self, _host: &str) -> HostRules {
        HostRules::default()
    }
    async fn crawl(&self, _cx: &PluginContext, _url: &Url) -> Result<Vec<Url>, PluginError> {
        Ok(Vec::new())
    }
    async fn check(&self, _cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        let host = url.host_str().unwrap_or_default().to_string();
        self.starts.lock().unwrap().push(host.clone());
        {
            let mut running = self.running.lock().unwrap();
            let n = running.entry(host.clone()).or_default();
            *n += 1;
            let mut peak = self.peak.lock().unwrap();
            let p = peak.entry(host.clone()).or_default();
            *p = (*p).max(*n);
            let mut total = self.peak_total.lock().unwrap();
            total.0 += 1;
            total.1 = total.1.max(total.0);
        }
        tokio::time::sleep(HOLD).await;
        *self.running.lock().unwrap().get_mut(&host).unwrap() -= 1;
        self.peak_total.lock().unwrap().0 -= 1;
        if url.path() == "/fail" {
            return Err(PluginError::Failed("scripted failure".into()));
        }
        Ok(CheckResult {
            name: "scripted".into(),
            size: Some(1),
            availability: Availability::Online,
            resumable: None,
            checksum: None,
        })
    }
    async fn resolve(
        &self,
        _cx: &PluginContext,
        url: &Url,
        _answer: Option<String>,
    ) -> Result<Resolved, PluginError> {
        Ok(Resolved::Ready(ferrofetch_core::plugins::DownloadTarget {
            url: url.clone(),
            headers: vec![],
            cookies: vec![],
        }))
    }
}

async fn check_all(checker: &Checker, registry: &Registry, urls: &[Url]) -> Vec<CheckResult> {
    let cx = cx();
    futures::future::join_all(urls.iter().map(|u| checker.check(registry, &cx, u))).await
}

#[tokio::test]
async fn checker_respects_per_host_limit() {
    let plugin = Arc::new(Scripted::new(""));
    let registry = Registry::with(vec![plugin.clone()]);
    let urls: Vec<Url> = (0..6).map(|i| url(&format!("https://one.example/{i}"))).collect();
    let results = check_all(&Checker::new(4, 1), &registry, &urls).await;
    assert_eq!(results.len(), 6);
    assert!(results.iter().all(|r| r.availability == Availability::Online));
    assert_eq!(plugin.peak("one.example"), 1);

    // The same checks with room for two per host do overlap, so the measure can see it.
    let plugin = Arc::new(Scripted::new(""));
    let registry = Registry::with(vec![plugin.clone()]);
    check_all(&Checker::new(4, 2), &registry, &urls).await;
    assert_eq!(plugin.peak("one.example"), 2);
}

#[tokio::test]
async fn checker_respects_total_limit_and_waiting_hosts_hold_no_global_slot() {
    let plugin = Arc::new(Scripted::new(""));
    let registry = Registry::with(vec![plugin.clone()]);
    // Five checks of one host queue first, then one each of three other hosts. If a
    // check waiting for its host held a global slot, the busy host would fill both
    // global slots and the others would wait behind it.
    let mut urls: Vec<Url> = (0..5).map(|i| url(&format!("https://busy.example/{i}"))).collect();
    urls.extend(["a", "b", "c"].iter().map(|h| url(&format!("https://{h}.example/x"))));
    let checker = Checker::new(2, 1);
    check_all(&checker, &registry, &urls).await;
    assert_eq!(plugin.peak_total(), 2);
    assert_eq!(plugin.peak("busy.example"), 1);
    // The second total slot goes to the first other host at once, beside the first busy
    // check. Had the waiting busy checks taken it, a.example would start only after
    // several busy checks.
    let starts = plugin.starts();
    assert_eq!(starts[..2], ["busy.example", "a.example"], "{starts:?}");
}

#[tokio::test]
async fn checker_without_plugin_is_unsupported_and_errors_are_unknown() {
    let plugin = Arc::new(Scripted::new(""));
    let registry = Registry::with_builtin();
    let checker = Checker::new(4, 1);
    let got = checker.check(&registry, &cx(), &url("ftp://files.example/dir/z.iso")).await;
    assert_eq!(got.availability, Availability::Unsupported);
    assert_eq!(got.name, "z.iso");
    let registry = Registry::with(vec![plugin]);
    let got = checker.check(&registry, &cx(), &url("https://h.example/fail")).await;
    assert_eq!(got.availability, Availability::Unknown);
    assert_eq!(got.name, "fail");
}

#[tokio::test]
async fn checker_with_direct_http_against_server() {
    let server = TestServer::start().await;
    let a = server.add_file("/a.zip", pattern_bytes(1_000, 1), Behaviour::default());
    let b = format!("http://127.0.0.1:{}/b.zip", server.port());
    let registry = Registry::with_builtin();
    let results = check_all(&Checker::new(4, 1), &registry, &[url(&a), url(&b)]).await;
    assert_eq!(results[0].availability, Availability::Online);
    assert_eq!(results[0].size, Some(1_000));
    assert_eq!(results[1].availability, Availability::Offline);
}
