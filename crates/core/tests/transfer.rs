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
        Limiter::unlimited(),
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
                Limiter::unlimited(),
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

// ---- retries, existing files, checksums ----

use ferrofetch_core::fault::fail_writes_after;
use ferrofetch_core::{
    checksum_from_url, next_free_name, parse_checksum_file, run_with_retries, verify, RetryPolicy,
};
use ferrofetch_shared::{Checksum, ChecksumKind};
use sha2::{Digest, Sha256};

fn sha256_of(data: &[u8]) -> Checksum {
    Checksum { kind: ChecksumKind::Sha256, hex: hex::encode(Sha256::digest(data)) }
}

async fn with_retries(
    req: DownloadRequest,
    max_retries: u32,
    waits: &std::sync::Mutex<Vec<u32>>,
) -> Result<PathBuf, TransferError> {
    run_with_retries(
        &reqwest::Client::new(),
        req,
        Arc::new(CountingSink::default()),
        Limiter::unlimited(),
        CancellationToken::new(),
        RetryPolicy::for_tests(max_retries),
        |secs| waits.lock().unwrap().push(secs),
    )
    .await
}

#[tokio::test]
async fn retries_then_succeeds() {
    let server = TestServer::start().await;
    let data = pattern_bytes(64 * 1024, 3);
    let url =
        server.add_file("/r.bin", data.clone(), Behaviour { fail_first: 2, ..Behaviour::default() });
    let target = temp_dir("retry-ok").join("r.bin");
    let waits = std::sync::Mutex::new(vec![]);

    let path = with_retries(request(&url, &target), 5, &waits).await.unwrap();

    assert_eq!(std::fs::read(path).unwrap(), data);
    assert_eq!(server.hits("/r.bin"), 3);
    assert_eq!(waits.lock().unwrap().len(), 2, "one wait per retry");
}

#[tokio::test]
async fn gives_up_after_max() {
    let server = TestServer::start().await;
    let url = server.add_file(
        "/g.bin",
        pattern_bytes(1024, 1),
        Behaviour { fail_first: 99, ..Behaviour::default() },
    );
    let target = temp_dir("retry-giveup").join("g.bin");

    let result = with_retries(request(&url, &target), 2, &std::sync::Mutex::new(vec![])).await;

    assert_eq!(result, Err(TransferError::Http(503)));
    assert_eq!(server.hits("/g.bin"), 3, "first attempt plus two retries");
}

#[tokio::test]
async fn does_not_retry_404() {
    let server = TestServer::start().await;
    let url = server.add_file("/known.bin", vec![1], Behaviour::default());
    let missing = url.replace("known", "missing");
    let target = temp_dir("retry-404").join("m.bin");
    let waits = std::sync::Mutex::new(vec![]);

    let result = with_retries(request(&missing, &target), 5, &waits).await;

    assert_eq!(result, Err(TransferError::Http(404)));
    assert!(waits.lock().unwrap().is_empty(), "a 404 is final, nothing was waited for");
}

#[tokio::test]
async fn cancel_during_wait_returns_promptly() {
    let server = TestServer::start().await;
    let url = server.add_file(
        "/c.bin",
        pattern_bytes(1024, 1),
        Behaviour { fail_first: 99, ..Behaviour::default() },
    );
    let target = temp_dir("retry-cancel").join("c.bin");
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();

    let started = std::time::Instant::now();
    // The real policy would wait 2 s; the cancel arrives from inside `on_wait`.
    let result = run_with_retries(
        &reqwest::Client::new(),
        request(&url, &target),
        Arc::new(CountingSink::default()),
        Limiter::unlimited(),
        cancel,
        RetryPolicy::new(5),
        move |_| canceller.cancel(),
    )
    .await;

    assert_eq!(result, Err(TransferError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(1), "did not sit out the wait");
}

#[test]
fn next_free_name_counts_up() {
    let dir = temp_dir("free-name");
    let target = dir.join("a.zip");
    assert_eq!(next_free_name(&target), dir.join("a (2).zip"));
    std::fs::write(dir.join("a (2).zip"), b"x").unwrap();
    assert_eq!(next_free_name(&target), dir.join("a (3).zip"));
    // A `.part` of another download holds the name too.
    std::fs::write(dir.join("a (3).zip.part"), b"x").unwrap();
    assert_eq!(next_free_name(&target), dir.join("a (4).zip"));
}

#[tokio::test]
async fn checksum_match_ok() {
    let server = TestServer::start().await;
    let data = pattern_bytes(300 * 1024, 5);
    let url = server.add_file("/ok.bin", data.clone(), Behaviour::default());
    let target = temp_dir("sum-ok").join("ok.bin");
    for max_chunks in [1, 4] {
        let _ = std::fs::remove_file(&target);
        let mut req = request(&url, &target);
        req.max_chunks = max_chunks;
        // Upper-case digest: comparison ignores case.
        let mut expected = sha256_of(&data);
        expected.hex = expected.hex.to_ascii_uppercase();
        req.expected = Some(expected);
        let path = download(req, Arc::new(CountingSink::default())).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), data);
    }
}

#[tokio::test]
async fn checksum_mismatch_fails() {
    let server = TestServer::start().await;
    let data = pattern_bytes(300 * 1024, 5);
    let url = server.add_file("/bad.bin", data.clone(), Behaviour::default());
    let dir = temp_dir("sum-bad");
    for (name, max_chunks) in [("single.bin", 1), ("ranged.bin", 4)] {
        let target = dir.join(name);
        let mut req = request(&url, &target);
        req.max_chunks = max_chunks;
        req.expected = Some(sha256_of(b"something else"));

        let result = download(req, Arc::new(CountingSink::default())).await;

        assert_eq!(result, Err(TransferError::Checksum), "{name}");
        assert!(!target.exists(), "{name}: the target must not appear");
        assert!(!part_of(&target).exists(), "{name}: the bad .part is removed");
        assert!(!PathBuf::from(format!("{}.state", part_of(&target).display())).exists());
    }
}

#[tokio::test]
async fn checksum_from_link_fragment_is_honoured() {
    let server = TestServer::start().await;
    let data = pattern_bytes(10_000, 2);
    let url = server.add_file("/frag.bin", data.clone(), Behaviour::default());
    let dir = temp_dir("sum-frag");

    let good = format!("{url}#sha256={}", sha256_of(&data).hex);
    assert!(download(request(&good, &dir.join("g.bin")), Arc::new(CountingSink::default()))
        .await
        .is_ok());

    let bad = format!("{url}#sha256={}", sha256_of(b"nope").hex);
    let result = download(request(&bad, &dir.join("b.bin")), Arc::new(CountingSink::default())).await;
    assert_eq!(result, Err(TransferError::Checksum));
}

#[tokio::test]
async fn verify_hashes_file_for_every_kind() {
    let path = temp_dir("verify").join("v.txt");
    std::fs::write(&path, b"abc").unwrap();
    for (kind, hex) in [
        (ChecksumKind::Crc32, "352441c2"),
        (ChecksumKind::Md5, "900150983cd24fb0d6963f7d28e17f72"),
        (ChecksumKind::Sha1, "a9993e364706816aba3e25717850c26c9cd0d89d"),
        (
            ChecksumKind::Sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
    ] {
        verify(&path, &Checksum { kind, hex: hex.to_ascii_uppercase() }).await.unwrap();
        let wrong = Checksum { kind, hex: "0".repeat(hex.len()) };
        assert_eq!(verify(&path, &wrong).await, Err(TransferError::Checksum));
    }
}

#[test]
fn checksum_from_url_fragment() {
    let md5 = "d41d8cd98f00b204e9800998ecf8427e";
    let url = Url::parse(&format!("http://h/f.zip#md5={}", md5.to_ascii_uppercase())).unwrap();
    let c = checksum_from_url(&url).unwrap();
    assert_eq!((c.kind, c.hex.as_str()), (ChecksumKind::Md5, md5));

    let crc = Url::parse("http://h/f#crc32=CBF43926").unwrap();
    assert_eq!(checksum_from_url(&crc).unwrap().hex, "cbf43926");
    let sha1 = Url::parse("http://h/f#sha1=da39a3ee5e6b4b0d3255bfef95601890afd80709").unwrap();
    assert_eq!(checksum_from_url(&sha1).unwrap().kind, ChecksumKind::Sha1);
    let sha256 = format!("http://h/f#sha256={}", "ab".repeat(32));
    assert_eq!(checksum_from_url(&Url::parse(&sha256).unwrap()).unwrap().kind, ChecksumKind::Sha256);

    for none in ["http://h/f.zip", "http://h/f#md5=zz", "http://h/f#md5=abcd", "http://h/f#section"] {
        assert!(checksum_from_url(&Url::parse(none).unwrap()).is_none(), "{none}");
    }
}

#[test]
fn parses_sfv_and_md5_files() {
    let sfv = "; generated by tool\r\n\r\nfile one.bin CBF43926\r\nsub/two.bin 00000001\nbroken line\nthree.bin ZZZZZZZZ\n";
    let parsed = parse_checksum_file("set.SFV", sfv);
    let names: Vec<&str> = parsed.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["file one.bin", "two.bin"]);
    assert_eq!(parsed[0].1, Checksum { kind: ChecksumKind::Crc32, hex: "cbf43926".into() });

    let md5 = "\u{feff}D41D8CD98F00B204E9800998ECF8427E  a.bin\n\
               900150983cd24fb0d6963f7d28e17f72 *dir\\b c.bin\n\
               MD5 (c.bin) = 0cc175b9c0f1b6a831c399e269772661\n\
               not a checksum\n\
               abc  \n";
    let parsed = parse_checksum_file("SUMS.md5", md5);
    let got: Vec<(&str, &str)> = parsed.iter().map(|(n, c)| (n.as_str(), c.hex.as_str())).collect();
    assert_eq!(
        got,
        [
            ("a.bin", "d41d8cd98f00b204e9800998ecf8427e"),
            ("b c.bin", "900150983cd24fb0d6963f7d28e17f72"),
            ("c.bin", "0cc175b9c0f1b6a831c399e269772661"),
        ]
    );
    assert!(parsed.iter().all(|(_, c)| c.kind == ChecksumKind::Md5));

    let sha1 = parse_checksum_file("x.sha1", "da39a3ee5e6b4b0d3255bfef95601890afd80709  e\n");
    assert_eq!(sha1[0].1.kind, ChecksumKind::Sha1);
    let sha256 = parse_checksum_file("x.sha256", &format!("{}  e\n", "cd".repeat(32)));
    assert_eq!(sha256[0].1.kind, ChecksumKind::Sha256);
    assert!(parse_checksum_file("x.txt", "d41d8cd98f00b204e9800998ecf8427e  a\n").is_empty());
}

#[tokio::test]
async fn unwritable_folder_is_disk_error() {
    let server = TestServer::start().await;
    let url = server.add_file("/d.bin", pattern_bytes(1024, 1), Behaviour::default());
    let dir = temp_dir("unwritable");
    let blocker = dir.join("not-a-folder");
    std::fs::write(&blocker, b"i am a file").unwrap();

    let result = download(request(&url, &blocker.join("d.bin")), Arc::new(CountingSink::default())).await;

    match result {
        Err(TransferError::Disk(message)) => {
            assert!(message.contains("not-a-folder"), "message names the path: {message}")
        }
        other => panic!("expected a disk error, got {other:?}"),
    }
}

#[tokio::test]
async fn disk_error_keeps_part() {
    let server = TestServer::start().await;
    let url = server.add_file("/k.bin", pattern_bytes(512 * 1024, 4), Behaviour::default());
    let target = temp_dir("disk-keep").join("k.bin");
    // Enough for a few pieces, so something is on disk worth resuming.
    let _fault = fail_writes_after(&target, 64 * 1024);
    let mut req = request(&url, &target);
    req.max_chunks = 2;

    let result = download(req, Arc::new(CountingSink::default())).await;

    assert!(matches!(result, Err(TransferError::Disk(_))), "{result:?}");
    assert!(part_of(&target).exists(), ".part kept for a resume");
    assert!(
        PathBuf::from(format!("{}.state", part_of(&target).display())).exists(),
        ".part.state kept for a resume"
    );
    assert!(!target.exists());
}

/// Servers that force the single-connection path: one ignores `Range` but sends a length,
/// the other has no ranges and no `Content-Length` (size unknown until the body ends).
fn single_path_behaviours() -> [(&'static str, Behaviour); 2] {
    [
        ("known-length", Behaviour { ignore_range: true, ..Behaviour::default() }),
        (
            "unknown-length",
            Behaviour { ranges: false, content_length: false, ..Behaviour::default() },
        ),
    ]
}

#[tokio::test]
async fn single_path_checksum_match_ok() {
    let server = TestServer::start().await;
    let data = pattern_bytes(300 * 1024, 9);
    let dir = temp_dir("single-sum-ok");
    for (name, behaviour) in single_path_behaviours() {
        let url = server.add_file(&format!("/{name}.bin"), data.clone(), behaviour);
        let target = dir.join(format!("{name}.bin"));
        let mut req = request(&url, &target);
        req.max_chunks = 4;
        req.expected = Some(sha256_of(&data));

        let path = download(req, Arc::new(CountingSink::default())).await.unwrap();

        assert_eq!(std::fs::read(path).unwrap(), data, "{name}");
        assert!(!part_of(&target).exists(), "{name}");
    }
}

#[tokio::test]
async fn single_path_checksum_mismatch_fails() {
    let server = TestServer::start().await;
    let data = pattern_bytes(300 * 1024, 9);
    let dir = temp_dir("single-sum-bad");
    for (name, behaviour) in single_path_behaviours() {
        let url = server.add_file(&format!("/{name}.bin"), data.clone(), behaviour);
        let target = dir.join(format!("{name}.bin"));
        let mut req = request(&url, &target);
        req.max_chunks = 4;
        req.expected = Some(sha256_of(b"something else"));

        let result = download(req, Arc::new(CountingSink::default())).await;

        assert_eq!(result, Err(TransferError::Checksum), "{name}");
        assert!(!target.exists(), "{name}: the target must not appear");
        assert!(!part_of(&target).exists(), "{name}: the bad .part is removed");
        assert!(
            !PathBuf::from(format!("{}.state", part_of(&target).display())).exists(),
            "{name}: no state file"
        );
    }
}
