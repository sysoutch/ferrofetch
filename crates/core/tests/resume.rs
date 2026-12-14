//! Chunked transfers, resume from the state file, and the fallbacks for servers
//! whose range support cannot be trusted.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrofetch_core::{
    plan_chunks, run_download, DownloadRequest, Limiter, ProgressSink, TransferError,
    TransferState,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

const MIB: usize = 1024 * 1024;
/// Upper bound for anything a test waits on; generous so slow machines do not flake.
const WAIT: Duration = Duration::from_secs(60);

/// Records every call so tests can check totals and connection counts, not just the end state.
#[derive(Default)]
struct RecordingSink {
    bytes: AtomicU64,
    totals: Mutex<Vec<Option<u64>>>,
    connections: Mutex<Vec<u8>>,
}

impl RecordingSink {
    fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::SeqCst)
    }
    fn totals(&self) -> Vec<Option<u64>> {
        self.totals.lock().unwrap().clone()
    }
    fn connections(&self) -> Vec<u8> {
        self.connections.lock().unwrap().clone()
    }
}

impl ProgressSink for RecordingSink {
    fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
    }
    fn set_total(&self, total: Option<u64>) {
        self.totals.lock().unwrap().push(total);
    }
    fn set_connections(&self, n: u8) {
        self.connections.lock().unwrap().push(n);
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ff-resume-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(url: &str, target: &Path, max_chunks: u8) -> DownloadRequest {
    DownloadRequest {
        url: Url::parse(url).unwrap(),
        headers: vec![],
        target: target.to_path_buf(),
        max_chunks,
        basic_auth: None,
        expected: None,
    }
}

fn part_of(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", target.display()))
}

fn state_of(target: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part.state", target.display()))
}

fn read_state(target: &Path) -> TransferState {
    serde_json::from_slice(&std::fs::read(state_of(target)).unwrap()).unwrap()
}

fn spawn_download(
    req: DownloadRequest,
    sink: Arc<RecordingSink>,
    cancel: CancellationToken,
) -> JoinHandle<Result<PathBuf, TransferError>> {
    tokio::spawn(async move {
        run_download(&reqwest::Client::new(), req, sink, Limiter::unlimited(), cancel)
            .await
    })
}

async fn download(req: DownloadRequest, sink: Arc<RecordingSink>) -> Result<PathBuf, TransferError> {
    let task = spawn_download(req, sink, CancellationToken::new());
    tokio::time::timeout(WAIT, task).await.expect("download hung").unwrap()
}

/// Polls until `cond` holds; the timeout only guards against a hung test.
async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// Starts a download, cancels it once `fraction` of `len` is on disk, and returns the sink.
async fn cancel_part_way(url: &str, target: &Path, len: usize, fraction: f64) -> Arc<RecordingSink> {
    let sink = Arc::new(RecordingSink::default());
    let cancel = CancellationToken::new();
    let task = spawn_download(request(url, target, 4), sink.clone(), cancel.clone());
    let threshold = (len as f64 * fraction) as u64;
    wait_for("partial progress", || sink.bytes() >= threshold).await;
    cancel.cancel();
    let result = tokio::time::timeout(WAIT, task).await.expect("cancel hung").unwrap();
    assert_eq!(result, Err(TransferError::Cancelled));
    assert_eq!(sink.connections().last(), Some(&0), "a cancelled download shows 0");
    sink
}

#[test]
fn plan_splits_evenly() {
    let total: u64 = 10 << 20;
    let p = plan_chunks(total, 4);
    assert_eq!(p.chunks.len(), 4);
    assert_eq!(p.chunks[0].start, 0);
    assert_eq!(p.chunks[3].end, total - 1);
    for pair in p.chunks.windows(2) {
        assert_eq!(pair[1].start, pair[0].end + 1, "chunks must be contiguous: {pair:?}");
    }
    let sizes: Vec<u64> = p.chunks.iter().map(|c| c.end - c.start + 1).collect();
    assert_eq!(sizes.iter().sum::<u64>(), total);
    assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1, "{sizes:?}");
    assert!(p.chunks.iter().all(|c| c.done == 0));
}

#[test]
fn small_file_gets_one_chunk() {
    let p = plan_chunks(500_000, 4);
    assert_eq!(p.chunks.len(), 1);
    assert_eq!((p.chunks[0].start, p.chunks[0].end), (0, 499_999));
}

#[test]
fn chunk_count_respects_min_size_and_limits() {
    // 3.5 MiB holds three whole 1 MiB chunks, so no more than three even when eight are allowed.
    assert_eq!(plan_chunks(3 * MIB as u64 + MIB as u64 / 2, 8).chunks.len(), 3);
    assert_eq!(plan_chunks(100 << 20, 1).chunks.len(), 1);
    // Zero is treated as one, not as "no connections".
    assert_eq!(plan_chunks(100 << 20, 0).chunks.len(), 1);
    assert!(plan_chunks(0, 4).chunks.is_empty());
}

#[tokio::test]
async fn four_chunks_use_four_connections() {
    let server = TestServer::start().await;
    let data = pattern_bytes(8 * MIB, 11);
    // Throttled so the four 2 MiB chunks are certainly in flight at the same time.
    let b = Behaviour { throttle_bps: Some(2_000_000), ..Behaviour::default() };
    let url = server.add_file("/four.bin", data.clone(), b);
    let target = temp_dir("four").join("four.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.max_parallel("/four.bin"), 4);
    // The probe request is reused as the first chunk's connection, so no extra GET.
    assert_eq!(server.hits("/four.bin"), 4);
    assert_eq!(sink.bytes(), data.len() as u64);
    assert_eq!(sink.totals(), vec![Some(data.len() as u64)]);
    assert_eq!(sink.connections().first(), Some(&4));
    assert_eq!(sink.connections().last(), Some(&0), "back to 0 once finished");
    assert!(!part_of(&target).exists());
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn resumes_after_cancel() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let data = pattern_bytes(len, 12);
    let b = Behaviour { throttle_bps: Some(400_000), ..Behaviour::default() };
    let url = server.add_file("/resume.bin", data.clone(), b);
    let target = temp_dir("resume").join("resume.bin");

    let first = cancel_part_way(&url, &target, len, 0.4).await;

    assert!(part_of(&target).exists());
    assert!(!target.exists());
    // The state is flushed on stop and claims exactly the bytes that reached the disk.
    let state = read_state(&target);
    let claimed: u64 = state.chunks.iter().map(|c| c.done).sum();
    assert_eq!(claimed, first.bytes());
    assert_eq!(state.total, Some(len as u64));
    assert_eq!(state.chunks.len(), 4);

    let served_before = server.bytes_served("/resume.bin");
    let second = Arc::new(RecordingSink::default());
    download(request(&url, &target, 4), second.clone()).await.unwrap();
    let served = server.bytes_served("/resume.bin") - served_before;

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert!(served < (len as u64) * 7 / 10, "second run fetched {served} of {len} bytes");
    // Already-present bytes are reported once at the start, so the total comes out right.
    assert_eq!(second.bytes(), len as u64);
    assert!(!part_of(&target).exists());
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn resumes_after_dropped_connection() {
    let server = TestServer::start().await;
    let len = 8 * MIB;
    let data = pattern_bytes(len, 13);
    // Every response dies after 1 MiB, so each 2 MiB chunk needs exactly one reconnect.
    let b = Behaviour { drop_after: Some(MIB as u64), ..Behaviour::default() };
    let url = server.add_file("/drop.bin", data.clone(), b);
    let target = temp_dir("drop").join("drop.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.hits("/drop.bin"), 8, "one first attempt and one retry per chunk");
    // Retries continue where the chunk stopped instead of starting it over.
    let served = server.bytes_served("/drop.bin");
    assert!(served < (len as u64) * 5 / 4, "fetched {served} bytes for a {len} byte file");
    assert_eq!(sink.bytes(), len as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn many_drops_still_finish_while_each_attempt_progresses() {
    let server = TestServer::start().await;
    let len = 600_000;
    let data = pattern_bytes(len, 29);
    // One worker, and every answer dies after 100 KB: five drops, more than CHUNK_RETRIES.
    let b = Behaviour { drop_after: Some(100_000), ..Behaviour::default() };
    let url = server.add_file("/many-drops.bin", data.clone(), b);
    let target = temp_dir("many-drops").join("many-drops.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 1), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.hits("/many-drops.bin"), 6, "each reconnect continues where it stopped");
    assert_eq!(sink.bytes(), len as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn worker_gives_up_after_three_attempts_without_progress() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    // Slow first answers that die after 100 KB; once bytes flow, nothing gets anywhere.
    let b = Behaviour { throttle_bps: Some(200_000), drop_after: Some(100_000), ..Behaviour::default() };
    let url = server.add_file("/flaky.bin", pattern_bytes(len, 14), b);
    let target = temp_dir("flaky").join("flaky.bin");
    let sink = Arc::new(RecordingSink::default());
    let task = spawn_download(request(&url, &target, 4), sink.clone(), CancellationToken::new());

    wait_for("first bytes", || sink.bytes() > 0).await;
    server.set_behaviour("/flaky.bin", Behaviour { drop_after: Some(0), ..Behaviour::default() });
    let err = tokio::time::timeout(WAIT, task).await.expect("download hung").unwrap().unwrap_err();

    assert!(matches!(err, TransferError::Network(_)), "got {err:?}");
    assert_eq!(sink.connections().first(), Some(&4));
    assert_eq!(sink.connections().last(), Some(&0), "a failed download shows 0");
    // At most one answer with bytes plus three empty ones per worker.
    assert!(server.hits("/flaky.bin") <= 16, "hits: {}", server.hits("/flaky.bin"));
    // Bytes were written, so both files stay for a later resume and agree with the sink.
    assert!(part_of(&target).exists());
    let claimed: u64 = read_state(&target).chunks.iter().map(|c| c.done).sum();
    assert!(claimed > 0);
    assert_eq!(claimed, sink.bytes());
}

#[tokio::test]
async fn no_progress_at_all_fails_and_leaves_nothing() {
    let server = TestServer::start().await;
    // Every answer dies before its first byte. Whether the probe already fails or the
    // workers give up after three empty attempts each, nothing was written, so nothing stays.
    let b = Behaviour { drop_after: Some(0), ..Behaviour::default() };
    let url = server.add_file("/dead.bin", pattern_bytes(2 * MIB, 30), b);
    let target = temp_dir("dead").join("dead.bin");

    let err = download(request(&url, &target, 2), Arc::new(RecordingSink::default()))
        .await
        .unwrap_err();

    assert!(matches!(err, TransferError::Network(_)), "got {err:?}");
    assert!(!part_of(&target).exists());
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn changed_file_restarts_from_zero() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let old = pattern_bytes(len, 15);
    let b = Behaviour {
        throttle_bps: Some(400_000),
        etag: Some("\"v1\"".into()),
        ..Behaviour::default()
    };
    let url = server.add_file("/changed.bin", old.clone(), b);
    let target = temp_dir("changed").join("changed.bin");

    cancel_part_way(&url, &target, len, 0.25).await;
    assert_eq!(read_state(&target).etag.as_deref(), Some("\"v1\""));

    // Same size, new content and ETag: stitching the halves together would corrupt the file.
    let new = pattern_bytes(len, 16);
    assert_ne!(old, new);
    server.replace_file("/changed.bin", new.clone());
    server.set_behaviour("/changed.bin", Behaviour { etag: Some("\"v2\"".into()), ..Behaviour::default() });
    let sink = Arc::new(RecordingSink::default());
    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), new);
    // Nothing of the old download counts toward the new one.
    assert_eq!(sink.bytes(), len as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn changed_size_restarts_from_zero() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let b = Behaviour { throttle_bps: Some(400_000), ..Behaviour::default() };
    let url = server.add_file("/grown.bin", pattern_bytes(len, 17), b);
    let target = temp_dir("grown").join("grown.bin");

    cancel_part_way(&url, &target, len, 0.25).await;

    // No validators at all, only the size differs.
    let new = pattern_bytes(len + MIB, 18);
    server.replace_file("/grown.bin", new.clone());
    server.set_behaviour("/grown.bin", Behaviour::default());
    let sink = Arc::new(RecordingSink::default());
    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), new);
    assert_eq!(sink.bytes(), new.len() as u64);
}

#[tokio::test]
async fn state_without_part_starts_from_zero() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let data = pattern_bytes(len, 19);
    let b = Behaviour { throttle_bps: Some(400_000), ..Behaviour::default() };
    let url = server.add_file("/lost.bin", data.clone(), b);
    let target = temp_dir("lost").join("lost.bin");

    cancel_part_way(&url, &target, len, 0.25).await;
    std::fs::remove_file(part_of(&target)).unwrap();
    assert!(state_of(&target).exists());

    server.set_behaviour("/lost.bin", Behaviour::default());
    let sink = Arc::new(RecordingSink::default());
    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(sink.bytes(), len as u64, "no progress may be claimed without the .part");
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn part_without_state_starts_from_zero() {
    let server = TestServer::start().await;
    let len = 2 * MIB;
    let data = pattern_bytes(len, 20);
    let url = server.add_file("/orphan.bin", data.clone(), Behaviour::default());
    let target = temp_dir("orphan").join("orphan.bin");
    // A full-size .part says nothing about progress: it is pre-allocated. Fill it with junk.
    std::fs::write(part_of(&target), vec![0xAB; len]).unwrap();
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(sink.bytes(), len as u64);
}

#[tokio::test]
async fn complete_state_only_confirms_and_renames() {
    // A run that stopped after its last write but before the rename.
    let server = TestServer::start().await;
    let len = 3 * MIB;
    let data = pattern_bytes(len, 28);
    let url = server.add_file("/done.bin", data.clone(), Behaviour::default());
    let target = temp_dir("done").join("done.bin");
    std::fs::write(part_of(&target), &data).unwrap();
    let mut chunks = plan_chunks(len as u64, 3).chunks;
    for c in &mut chunks {
        c.done = c.end - c.start + 1;
    }
    let state = TransferState { url: url.clone(), total: Some(len as u64), etag: None, last_modified: None, chunks };
    std::fs::write(state_of(&target), serde_json::to_vec(&state).unwrap()).unwrap();
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 3), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.bytes_served("/done.bin"), 1, "only the one-byte check is fetched");
    // No worker was needed, yet the count is still reset for the UI.
    assert_eq!(sink.connections(), vec![0]);
    assert_eq!(sink.bytes(), len as u64);
    assert!(!part_of(&target).exists());
    assert!(!state_of(&target).exists());
}

/// Puts a `.part` with known bytes next to a state path that cannot be deleted
/// (a non-empty folder), the way a locked stale state file would behave.
fn plant_unremovable_state(target: &Path, part_bytes: &[u8]) {
    std::fs::write(part_of(target), part_bytes).unwrap();
    let state = state_of(target);
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("keep"), b"x").unwrap();
}

async fn assert_unremovable_state_stops(b: Behaviour, name: &str) {
    let server = TestServer::start().await;
    let len = 2 * MIB;
    let url = server.add_file("/stuck.bin", pattern_bytes(len, 31), b);
    let target = temp_dir(name).join("stuck.bin");
    let junk = vec![0x5A; len];
    plant_unremovable_state(&target, &junk);

    let sink = Arc::new(RecordingSink::default());
    let err = download(request(&url, &target, 4), sink.clone()).await.unwrap_err();

    assert_eq!(sink.connections().last(), Some(&0), "even an early failure resets the count");
    match &err {
        TransferError::Disk(text) => assert!(text.contains(".part.state"), "names the path: {text}"),
        other => panic!("expected a disk error, got {other:?}"),
    }
    // Refusing before truncation: the old .part is exactly as it was.
    assert_eq!(std::fs::read(part_of(&target)).unwrap(), junk);
    assert!(!target.exists());
}

#[tokio::test]
async fn unremovable_state_fails_before_truncating_ranged() {
    assert_unremovable_state_stops(Behaviour::default(), "stuck-ranged").await;
}

#[tokio::test]
async fn unremovable_state_fails_before_truncating_single() {
    let b = Behaviour { ranges: false, ..Behaviour::default() };
    assert_unremovable_state_stops(b, "stuck-single").await;
}

#[tokio::test]
async fn no_ranges_means_one_connection() {
    let server = TestServer::start().await;
    let data = pattern_bytes(4 * MIB, 21);
    let b = Behaviour { ranges: false, ..Behaviour::default() };
    let url = server.add_file("/norange.bin", data.clone(), b);
    let target = temp_dir("norange").join("norange.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.max_parallel("/norange.bin"), 1);
    // The probe's full answer is the download; nothing is fetched twice.
    assert_eq!(server.hits("/norange.bin"), 1);
    assert_eq!(sink.connections(), vec![1, 0]);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn no_ranges_cancel_writes_no_state() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let b = Behaviour { ranges: false, throttle_bps: Some(400_000), ..Behaviour::default() };
    let url = server.add_file("/norange-cancel.bin", pattern_bytes(len, 22), b);
    let target = temp_dir("norange-cancel").join("x.bin");

    cancel_part_way(&url, &target, len, 0.1).await;

    // Without ranges there is nothing to resume from, so no state is promised.
    assert!(part_of(&target).exists());
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn no_content_length_still_finishes() {
    let server = TestServer::start().await;
    let data = pattern_bytes(3 * MIB, 23);
    // With ranges on, the Content-Range header would still reveal the size; turn both off.
    let b = Behaviour { content_length: false, ranges: false, ..Behaviour::default() };
    let url = server.add_file("/nolen.bin", data.clone(), b);
    let target = temp_dir("nolen").join("nolen.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert!(sink.totals().contains(&None), "set_total(None) expected: {:?}", sink.totals());
    assert_eq!(sink.bytes(), data.len() as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn no_content_length_with_ranges_uses_content_range_total() {
    let server = TestServer::start().await;
    let data = pattern_bytes(3 * MIB, 24);
    let b = Behaviour { content_length: false, ..Behaviour::default() };
    let url = server.add_file("/crlen.bin", data.clone(), b);
    let target = temp_dir("crlen").join("crlen.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(sink.totals(), vec![Some(data.len() as u64)]);
    assert_eq!(sink.connections().first(), Some(&3));
    assert_eq!(sink.connections().last(), Some(&0));
}

#[tokio::test]
async fn server_ignoring_range_falls_back() {
    let server = TestServer::start().await;
    let data = pattern_bytes(4 * MIB, 25);
    let b = Behaviour { ignore_range: true, ..Behaviour::default() };
    let url = server.add_file("/ignore.bin", data.clone(), b);
    let target = temp_dir("ignore").join("ignore.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(server.max_parallel("/ignore.bin"), 1);
    assert_eq!(sink.connections(), vec![1, 0]);
    assert_eq!(sink.bytes(), data.len() as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn wrong_content_range_falls_back() {
    let server = TestServer::start().await;
    let data = pattern_bytes(4 * MIB, 26);
    let b = Behaviour { wrong_content_range: true, ..Behaviour::default() };
    let url = server.add_file("/wrong.bin", data.clone(), b);
    let target = temp_dir("wrong").join("wrong.bin");
    let sink = Arc::new(RecordingSink::default());

    download(request(&url, &target, 4), sink.clone()).await.unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), data);
    assert_eq!(sink.connections(), vec![1, 0]);
    assert_eq!(sink.bytes(), data.len() as u64);
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn range_support_lost_mid_download_falls_back() {
    let server = TestServer::start().await;
    let len = 4 * MIB;
    let data = pattern_bytes(len, 27);
    // Slow responses that die after 200 KB: the first reconnect comes about two seconds in.
    let flaky = Behaviour { throttle_bps: Some(100_000), drop_after: Some(200_000), ..Behaviour::default() };
    let url = server.add_file("/lost-range.bin", data.clone(), flaky);
    let target = temp_dir("lost-range").join("lost-range.bin");
    let sink = Arc::new(RecordingSink::default());
    let task = spawn_download(request(&url, &target, 4), sink.clone(), CancellationToken::new());

    // Once bytes flow every worker holds a good 206; the reconnects that follow get a plain 200.
    wait_for("first bytes", || sink.bytes() > 0).await;
    server.set_behaviour("/lost-range.bin", Behaviour { ignore_range: true, ..Behaviour::default() });
    let result = tokio::time::timeout(WAIT, task).await.expect("download hung").unwrap();

    assert_eq!(result.unwrap(), target);
    assert_eq!(std::fs::read(&target).unwrap(), data);
    let connections = sink.connections();
    assert_eq!(connections.first(), Some(&4));
    // The plain restart runs on one connection, and the count ends at 0.
    assert_eq!(connections.last(), Some(&0), "{connections:?}");
    assert_eq!(connections[connections.len() - 2], 1, "{connections:?}");
    // The plain restart announces its size again; the chunked run alone would not.
    assert_eq!(sink.totals(), vec![Some(len as u64), Some(len as u64)]);
    // Bytes written before the restart must not be counted twice.
    assert_eq!(sink.bytes(), len as u64);
    assert!(!state_of(&target).exists());
}

// ------------------------------------------------- a file replaced while it downloads

const DROP_AFTER: u64 = 500_000;
const OLD_STAMP: &str = "Mon, 01 Jan 2024 00:00:00 GMT";
const NEW_STAMP: &str = "Tue, 02 Jan 2024 00:00:00 GMT";

/// Starts a one-connection download of a file whose connection drops after
/// `DROP_AFTER` bytes, swaps the served bytes for `new` (same size) while the first
/// connection is still sending the old ones, and returns the download's end. `during`
/// and `after` are how the file is served before and after the swap.
async fn replaced_mid_run(name: &str, during: Behaviour, after: Behaviour) -> (Vec<u8>, Vec<u8>, PathBuf, Arc<RecordingSink>) {
    let server = TestServer::start().await;
    let len = 2 * MIB;
    let (old, new) = (pattern_bytes(len, 31), pattern_bytes(len, 32));
    let path = format!("/{name}.bin");
    let slow = Behaviour { throttle_bps: Some(400_000), drop_after: Some(DROP_AFTER), ..during };
    let url = server.add_file(&path, old.clone(), slow);
    let target = temp_dir(name).join(format!("{name}.bin"));
    let sink = Arc::new(RecordingSink::default());
    let task = spawn_download(request(&url, &target, 1), sink.clone(), CancellationToken::new());
    wait_for("the first bytes", || sink.bytes() > 0).await;
    // The connection in flight keeps sending the old bytes until it drops; every
    // request from now on is answered from the new file.
    server.replace_file(&path, new.clone());
    server.set_behaviour(&path, after);
    tokio::time::timeout(WAIT, task).await.expect("download hung").unwrap().unwrap();
    (old, new, target, sink)
}

#[tokio::test]
async fn a_file_replaced_mid_run_restarts_by_its_etag() {
    let tag = |v: &str| Behaviour { etag: Some(format!("\"{v}\"")), ..Behaviour::default() };
    let (_, new, target, _) = replaced_mid_run("swapped-etag", tag("v1"), tag("v2")).await;
    let got = std::fs::read(&target).unwrap();
    assert!(got == new, "old and new bytes were stitched together");
    assert!(!state_of(&target).exists());
}

#[tokio::test]
async fn a_file_replaced_mid_run_restarts_by_its_last_modified() {
    let stamp = |v: &str| Behaviour { last_modified: Some(v.into()), ..Behaviour::default() };
    let (_, new, target, _) = replaced_mid_run("swapped-date", stamp(OLD_STAMP), stamp(NEW_STAMP)).await;
    let got = std::fs::read(&target).unwrap();
    assert!(got == new, "old and new bytes were stitched together");
}

#[tokio::test]
async fn a_weak_etag_is_not_used_but_the_date_beside_it_is() {
    // `If-Range` only ever matches a strong tag; a weak one would restart every reconnect.
    let both = |tag: &str, date: &str| Behaviour {
        etag: Some(format!("W/\"{tag}\"")),
        last_modified: Some(date.into()),
        ..Behaviour::default()
    };
    let (_, new, target, _) = replaced_mid_run("swapped-weak", both("v1", OLD_STAMP), both("v2", NEW_STAMP)).await;
    assert!(std::fs::read(&target).unwrap() == new, "old and new bytes were stitched together");
}

#[tokio::test]
async fn without_a_validator_a_reconnect_continues_as_before() {
    // Nothing to tell the two files apart by (same size): the reconnect continues.
    let (old, new, target, _) = replaced_mid_run("swapped-blind", Behaviour::default(), Behaviour::default()).await;
    let got = std::fs::read(&target).unwrap();
    let cut = DROP_AFTER as usize;
    assert!(got[..cut] == old[..cut] && got[cut..] == new[cut..]);
}

#[tokio::test]
async fn an_unchanged_file_with_a_validator_resumes_after_a_drop() {
    let server = TestServer::start().await;
    let len = 2 * MIB;
    let data = pattern_bytes(len, 33);
    let b = Behaviour { etag: Some("\"same\"".into()), drop_after: Some(DROP_AFTER), ..Behaviour::default() };
    let url = server.add_file("/steady.bin", data.clone(), b);
    let target = temp_dir("steady").join("steady.bin");
    let sink = Arc::new(RecordingSink::default());
    download(request(&url, &target, 1), sink.clone()).await.unwrap();
    assert!(std::fs::read(&target).unwrap() == data);
    assert_eq!(server.bytes_served("/steady.bin"), len as u64, "every reconnect continued, none restarted");
}

#[tokio::test]
async fn a_server_whose_validator_never_holds_still_delivers_one_whole_file() {
    // Every conditional range is answered with the whole file (tags that differ from
    // answer to answer, as mirrors behind one name can have): after one restart the
    // file comes on one plain connection instead of failing or restarting for ever.
    let server = TestServer::start().await;
    let len = 3 * MIB;
    let data = pattern_bytes(len, 34);
    let restless = Behaviour { etag: Some("\"a\"".into()), if_range_never_holds: true, ..Behaviour::default() };
    let url = server.add_file("/restless.bin", data.clone(), restless);
    let target = temp_dir("restless").join("restless.bin");
    let sink = Arc::new(RecordingSink::default());
    download(request(&url, &target, 3), sink.clone()).await.unwrap();
    assert!(std::fs::read(&target).unwrap() == data);
    let connections = sink.connections();
    assert_eq!(connections[connections.len() - 2], 1, "ended on one plain connection: {connections:?}");
    assert_eq!(sink.bytes(), len as u64, "no byte is counted twice");
    assert!(!state_of(&target).exists());
}
