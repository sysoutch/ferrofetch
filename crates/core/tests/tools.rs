//! Getting the video tool: downloading it from a release (served by the local test
//! server, never the real one), checking it against the release's sums, asking it for
//! its version (the fake tool), and the download going through the user's proxy.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::harness;
use ferrofetch_core::tools::{
    install_tool, sum_for, tool_version, HttpFetch, ReleaseFetch, DOWNLOAD_SUFFIX, TOOL_SUMS_FILE,
};
use ferrofetch_shared::{ProxyEntry, ProxyKind, ToolInstall};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const TOOL: &str = "yt-dlp.exe";
const TOOL_LEN: usize = 300_000;
/// Serving speed for the cut-off test: the whole file would take three seconds.
const PACE_BPS: u64 = 100_000;
/// Longest wait for the server to see a response end.
const WAIT: Duration = Duration::from_secs(10);
/// How often the server's counters are looked at while waiting.
const POLL: Duration = Duration::from_millis(20);

/// The fake tool, built with this crate's `test-util` feature.
fn fake_tool() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ferrofetch-faketool"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A sums list as the release writes it, naming `TOOL` with the sum of `tool_bytes`.
fn sums_for(tool_bytes: &[u8]) -> String {
    format!("{}  yt-dlp\n{}  {TOOL}\n{} *yt-dlp_macos\n", "1".repeat(64), sha256_hex(tool_bytes), "2".repeat(64))
}

/// A release on the test server: the tool and its sums list.
struct Release {
    server: TestServer,
    base: String,
    bytes: Vec<u8>,
    _tmp: TempDir,
    tools: PathBuf,
}

impl Release {
    async fn start(sums: impl FnOnce(&[u8]) -> String) -> Release {
        let server = TestServer::start().await;
        let bytes = pattern_bytes(TOOL_LEN, 7);
        server.add_file(&format!("/{TOOL}"), bytes.clone(), Behaviour::default());
        server.add_file(&format!("/{TOOL_SUMS_FILE}"), sums(&bytes).into_bytes(), Behaviour::default());
        let base = format!("http://127.0.0.1:{}/", server.port());
        let tmp = TempDir::new().unwrap();
        let tools = tmp.path().join("tools");
        Release { server, base, bytes, _tmp: tmp, tools }
    }

    async fn install(&self) -> Result<ToolInstall, String> {
        install_tool(&direct_fetch(), &self.base, TOOL, &self.tools).await
    }

    fn files(&self) -> Vec<String> {
        match std::fs::read_dir(&self.tools) {
            Ok(entries) => entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// A plain client, as the engine has one with no proxy switched on.
fn direct_fetch() -> HttpFetch {
    HttpFetch::new(reqwest::Client::builder().no_proxy().build().unwrap())
}

#[tokio::test]
async fn install_verifies_then_renames() {
    let release = Release::start(sums_for).await;
    let got = release.install().await.unwrap();
    let path = release.tools.join(TOOL);
    assert_eq!(got, ToolInstall { path: path.display().to_string(), updated: true });
    assert_eq!(std::fs::read(&path).unwrap(), release.bytes);
    assert_eq!(release.files(), [TOOL], "no {DOWNLOAD_SUFFIX} file is left");
}

#[tokio::test]
async fn a_wrong_checksum_keeps_nothing() {
    let release = Release::start(|_| sums_for(b"other bytes")).await;
    let err = release.install().await.unwrap_err();
    assert!(err.contains("does not match"), "{err}");
    assert!(release.files().is_empty(), "the tools folder holds {:?}", release.files());
}

#[tokio::test]
async fn a_release_without_the_files_line_is_refused() {
    let release = Release::start(|_| format!("{}  yt-dlp\n{}  yt-dlp.exe.zip\n", "1".repeat(64), "2".repeat(64))).await;
    let err = release.install().await.unwrap_err();
    assert!(err.contains("no checksum"), "{err}");
    assert_eq!(release.server.hits(&format!("/{TOOL}")), 0);
    assert!(release.files().is_empty());
}

#[tokio::test]
async fn an_unchanged_tool_is_not_fetched_again() {
    let release = Release::start(sums_for).await;
    assert!(release.install().await.unwrap().updated);
    let again = release.install().await.unwrap();
    assert!(!again.updated);
    assert_eq!(again.path, release.tools.join(TOOL).display().to_string());
    assert_eq!(release.server.hits(&format!("/{TOOL}")), 1);
}

#[tokio::test]
async fn a_changed_release_replaces_the_tool() {
    let release = Release::start(sums_for).await;
    release.install().await.unwrap();
    let newer = pattern_bytes(TOOL_LEN + 1_000, 9);
    release.server.replace_file(&format!("/{TOOL}"), newer.clone());
    release.server.replace_file(&format!("/{TOOL_SUMS_FILE}"), sums_for(&newer).into_bytes());
    let got = release.install().await.unwrap();
    assert!(got.updated);
    assert_eq!(std::fs::read(release.tools.join(TOOL)).unwrap(), newer);
    assert_eq!(release.files(), [TOOL]);
}

#[tokio::test]
async fn an_oversized_answer_is_cut_off() {
    let release = Release::start(sums_for).await;
    // Paced, so what the server counts is what the client asked for: unpaced, the whole
    // file fits into the loopback connection's buffers before the client can say no.
    let paced = |content_length| Behaviour { throttle_bps: Some(PACE_BPS), content_length, ..Behaviour::default() };
    release.server.set_behaviour(&format!("/{TOOL}"), paced(true));
    let url = format!("{}{TOOL}", release.base);
    assert!(direct_fetch().fetch(&url, 1000).await.is_err());

    // Without a stated length the body itself is cut off once it grows too long.
    let unsized_url = release.server.add_file("/unsized.exe", release.bytes.clone(), paced(false));
    assert!(direct_fetch().fetch(&unsized_url, 1000).await.is_err());
    for path in [format!("/{TOOL}"), "/unsized.exe".to_string()] {
        let deadline = Instant::now() + WAIT;
        while release.server.in_flight(&path) > 0 {
            assert!(Instant::now() < deadline, "{path}: the response never ended");
            tokio::time::sleep(POLL).await;
        }
        let served = release.server.bytes_served(&path);
        assert!(served < 100_000, "{path}: {served} bytes were read");
    }
}

#[tokio::test]
async fn only_web_addresses_are_fetched() {
    let err = direct_fetch().fetch("file:///etc/passwd", 1000).await.unwrap_err();
    assert!(err.contains("Only web addresses"), "{err}");
}

#[tokio::test]
async fn version_is_the_first_line() {
    assert_eq!(tool_version(&fake_tool()).await, Ok("2026.01.01-fake".to_string()));
    let err = tool_version(Path::new("ferrofetch-faketool")).await.unwrap_err();
    assert!(err.contains("full path"), "refused before anything ran: {err}");
}

#[test]
fn the_sums_list_built_here_reads_back() {
    let bytes = pattern_bytes(10, 1);
    assert_eq!(sum_for(&sums_for(&bytes), TOOL), Some(sha256_hex(&bytes)));
}

// ------------------------------------------------------------- the user's proxy

fn proxy(port: u16) -> ProxyEntry {
    ProxyEntry { id: 0, enabled: true, kind: ProxyKind::Http, host: "127.0.0.1".into(), port, username: None }
}

#[tokio::test]
async fn the_download_goes_through_the_users_proxy() {
    let h = harness().await;
    let release = Release::start(sums_for).await;
    let through = TestServer::start_proxy().await;
    h.settings(|s| s.connection.proxies = vec![proxy(through.port())]).await;
    let fetch = HttpFetch::new(h.engine.http_client().await.unwrap());
    let got = install_tool(&fetch, &release.base, TOOL, &release.tools).await.unwrap();
    assert!(got.updated);
    assert_eq!(through.requests(), 2, "the sums list and the tool both went through the proxy");
}

#[tokio::test]
async fn an_unusable_proxy_fails_instead_of_going_direct() {
    let h = harness().await;
    let release = Release::start(sums_for).await;
    // Bound but not listening: connecting is refused, and the port stays taken.
    let refusing = tokio::net::TcpSocket::new_v4().unwrap();
    refusing.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let closed = refusing.local_addr().unwrap().port();
    h.settings(|s| s.connection.proxies = vec![proxy(closed)]).await;
    let fetch = HttpFetch::new(h.engine.http_client().await.unwrap());
    assert!(install_tool(&fetch, &release.base, TOOL, &release.tools).await.is_err());
    assert!(fetch.fetch(&format!("{}{TOOL}", release.base), u64::MAX).await.is_err());
    assert_eq!(release.server.hits(&format!("/{TOOL_SUMS_FILE}")), 0);
    assert_eq!(release.server.hits(&format!("/{TOOL}")), 0, "nothing went out directly");
    assert!(release.files().is_empty());
}

#[tokio::test]
async fn a_proxy_switched_on_but_unusable_gives_no_client() {
    let h = harness().await;
    // Switched on, but with no address: no client can be built for it.
    h.settings(|s| s.connection.proxies = vec![ProxyEntry { host: String::new(), ..proxy(8080) }]).await;
    assert!(h.engine.http_client().await.is_err());
}
