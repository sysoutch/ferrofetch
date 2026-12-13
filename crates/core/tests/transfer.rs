//! End-to-end single-connection transfers against the local test server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_core::{run_download, DownloadRequest, Limiter, ProgressSink, TransferError};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tokio_util::sync::CancellationToken;
use url::Url;

const ONE_MIB: usize = 1024 * 1024;

#[derive(Default)]
struct CountingSink {
    bytes: AtomicU64,
    total: AtomicU64,
    connections: AtomicU64,
    /// Highest connection count reported, so a test can see what ran after it reset to 0.
    peak_connections: AtomicU64,
}

impl ProgressSink for CountingSink {
    fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
    }
    fn set_total(&self, total: Option<u64>) {
        self.total.store(total.unwrap_or(0), Ordering::SeqCst);
    }
    fn set_connections(&self, n: u8) {
        self.connections.store(n as u64, Ordering::SeqCst);
        self.peak_connections.fetch_max(n as u64, Ordering::SeqCst);
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ff-core-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(url: &str, target: &Path) -> DownloadRequest {
    DownloadRequest {
        url: Url::parse(url).unwrap(),
        headers: vec![],
        target: target.to_path_buf(),
        max_chunks: 1,
        basic_auth: None,
        expected: None,
    }
}

async fn download(req: DownloadRequest, sink: Arc<CountingSink>) -> Result<PathBuf, TransferError> {
    run_download(
        &reqwest::Client::new(),
        req,
        sink,
        Arc::new(Limiter::unlimited()),
        CancellationToken::new(),
    )
    .await
}

fn part_of(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", target.display()))
}

#[tokio::test]
async fn downloads_file_and_renames_part() {
    let server = TestServer::start().await;
    let data = pattern_bytes(ONE_MIB, 7);
    let url = server.add_file("/big.bin", data.clone(), Behaviour::default());
    let dir = temp_dir("ok");
    // The parent folder does not exist yet; the engine must create it.
    let target = dir.join("nested").join("big.bin");
    let sink = Arc::new(CountingSink::default());

    let path = download(request(&url, &target), sink.clone()).await.unwrap();

    assert_eq!(path, target);
    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert!(!part_of(&target).exists());
    assert_eq!(sink.bytes.load(Ordering::SeqCst), ONE_MIB as u64);
    assert_eq!(sink.total.load(Ordering::SeqCst), ONE_MIB as u64);
    // One connection while running; back to 0 once the download has ended.
    assert_eq!(sink.peak_connections.load(Ordering::SeqCst), 1);
    assert_eq!(sink.connections.load(Ordering::SeqCst), 0);
    assert_eq!(server.hits("/big.bin"), 1);
}

#[tokio::test]
async fn unknown_length_download_completes() {
    let server = TestServer::start().await;
    let data = pattern_bytes(50_000, 9);
    let b = Behaviour { content_length: false, ..Behaviour::default() };
    let url = server.add_file("/chunked.bin", data.clone(), b);
    let target = temp_dir("chunked").join("chunked.bin");

    download(request(&url, &target), Arc::new(CountingSink::default())).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
}

#[tokio::test]
async fn http_404_is_http_error() {
    let server = TestServer::start().await;
    let url = format!("http://127.0.0.1:{}/missing.bin", server.port());
    let target = temp_dir("404").join("missing.bin");

    let err = download(request(&url, &target), Arc::new(CountingSink::default()))
        .await
        .unwrap_err();

    assert_eq!(err, TransferError::Http(404));
    assert!(!target.exists());
    assert!(!part_of(&target).exists());
}

#[tokio::test]
async fn basic_auth_is_sent() {
    let server = TestServer::start().await;
    let data = pattern_bytes(1000, 1);
    let b = Behaviour { basic_auth: Some(("u".into(), "p".into())), ..Behaviour::default() };
    let url = server.add_file("/secret.bin", data.clone(), b);
    let dir = temp_dir("auth");

    let denied = dir.join("denied.bin");
    let err = download(request(&url, &denied), Arc::new(CountingSink::default()))
        .await
        .unwrap_err();
    assert_eq!(err, TransferError::Http(401));
    assert!(!denied.exists() && !part_of(&denied).exists());

    let granted = dir.join("granted.bin");
    let mut req = request(&url, &granted);
    req.basic_auth = Some(("u".into(), "p".into()));
    download(req, Arc::new(CountingSink::default())).await.unwrap();
    assert_eq!(std::fs::read(&granted).unwrap(), data);
}

#[tokio::test]
async fn custom_headers_are_sent() {
    // A server that requires basic auth proves headers reach it: send the credentials by header.
    let server = TestServer::start().await;
    let data = pattern_bytes(500, 2);
    let b = Behaviour { basic_auth: Some(("u".into(), "p".into())), ..Behaviour::default() };
    let url = server.add_file("/h.bin", data.clone(), b);
    let target = temp_dir("headers").join("h.bin");
    let mut req = request(&url, &target);
    req.headers.push(("Authorization".into(), "Basic dTpw".into())); // base64("u:p")

    download(req, Arc::new(CountingSink::default())).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
}

#[tokio::test]
async fn cancel_keeps_part_file() {
    let server = TestServer::start().await;
    // 200 KB/s over 1 MiB would take about five seconds, so cancelling lands mid-transfer.
    let b = Behaviour { throttle_bps: Some(200_000), ..Behaviour::default() };
    let url = server.add_file("/slow.bin", pattern_bytes(ONE_MIB, 3), b);
    let target = temp_dir("cancel").join("slow.bin");
    let sink = Arc::new(CountingSink::default());
    let cancel = CancellationToken::new();

    let task = tokio::spawn({
        let (req, sink, cancel) = (request(&url, &target), sink.clone(), cancel.clone());
        async move {
            run_download(
                &reqwest::Client::new(),
                req,
                sink,
                Arc::new(Limiter::unlimited()),
                cancel,
            )
            .await
        }
    });
    // Wait for real bytes so the check does not depend on connection speed.
    tokio::time::timeout(Duration::from_secs(10), async {
        while sink.bytes.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("transfer never started");
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    assert_eq!(result, Err(TransferError::Cancelled));
    assert!(part_of(&target).exists());
    assert!(!target.exists());
    assert_eq!(sink.peak_connections.load(Ordering::SeqCst), 1);
    assert_eq!(sink.connections.load(Ordering::SeqCst), 0, "a cancelled download shows 0");
}

#[tokio::test]
async fn stalled_connection_is_network_error_and_keeps_part() {
    let server = TestServer::start().await;
    // The first answer delivers some bytes slowly, then dies; nothing after it gets anywhere.
    let b = Behaviour { throttle_bps: Some(20_000), drop_after: Some(10_000), ..Behaviour::default() };
    let url = server.add_file("/drop.bin", pattern_bytes(100_000, 4), b);
    let target = temp_dir("drop").join("drop.bin");
    let sink = Arc::new(CountingSink::default());

    let task = tokio::spawn(download(request(&url, &target), sink.clone()));
    tokio::time::timeout(Duration::from_secs(10), async {
        while sink.bytes.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("transfer never started");
    // The first answer is still streaming (it drops after about half a second plus the
    // retry pause), so every reconnect sees this: a response that dies before any byte.
    server.set_behaviour("/drop.bin", Behaviour { drop_after: Some(0), ..Behaviour::default() });

    let err = tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .expect("download hung")
        .unwrap()
        .unwrap_err();

    assert!(matches!(err, TransferError::Network(_)), "got {err:?}");
    assert!(sink.bytes.load(Ordering::SeqCst) > 0);
    // Bytes were written, so both the part file and its progress record stay for a resume.
    assert!(part_of(&target).exists());
    assert!(PathBuf::from(format!("{}.part.state", target.display())).exists());
    assert!(!target.exists());
}

#[tokio::test]
async fn connection_refused_leaves_nothing() {
    // Bind then drop to find a port nothing listens on.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let target = temp_dir("refused").join("x.bin");

    let err = download(
        request(&format!("http://127.0.0.1:{port}/x.bin"), &target),
        Arc::new(CountingSink::default()),
    )
    .await
    .unwrap_err();

    assert!(matches!(err, TransferError::Network(_)), "got {err:?}");
    assert!(!part_of(&target).exists());
}
