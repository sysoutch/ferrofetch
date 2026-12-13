//! The shared speed limit and pause mode, checked against a real local server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrofetch_core::constants::{PAUSE_TRICKLE_BPS, READ_BLOCK};
use ferrofetch_core::{run_download, DownloadRequest, Limiter, ProgressSink, TransferError};
use ferrofetch_testserver::{pattern_bytes, Behaviour, TestServer};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;
/// Upper bound for anything a test waits on; generous so slow machines do not flake.
const WAIT: Duration = Duration::from_secs(60);
/// Upper bound for work that should take well under a second to a few seconds. It only
/// guards against a hang: the real assertions are the lower bounds (the limiter held the
/// speed down), and a loaded CI machine can make anything slow, so this is deliberately generous.
const HANG_GUARD: Duration = Duration::from_secs(15);
/// The pause test treats the byte counter as settled once it moved at most
/// `SETTLE_MAX_BYTES` during a window of `SETTLE_WINDOW`. The allowance sits well above what
/// the trickle lets through in the window (about 3 KiB) and far below the queue draining
/// at full speed, so only the leftover queue can keep it from settling.
const SETTLE_WINDOW: Duration = Duration::from_millis(300);
const SETTLE_MAX_BYTES: u64 = 8 * 1024;

#[derive(Default)]
struct CountingSink {
    bytes: AtomicU64,
}

impl CountingSink {
    fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::SeqCst)
    }
}

impl ProgressSink for CountingSink {
    fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
    }
    fn set_total(&self, _total: Option<u64>) {}
    fn set_connections(&self, _n: u8) {}
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ff-limits-{}-{name}", std::process::id()));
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

fn spawn_download(
    req: DownloadRequest,
    sink: Arc<CountingSink>,
    limiter: Arc<Limiter>,
) -> JoinHandle<Result<PathBuf, TransferError>> {
    tokio::spawn(async move {
        run_download(&reqwest::Client::new(), req, sink, limiter, CancellationToken::new()).await
    })
}

async fn finish(task: JoinHandle<Result<PathBuf, TransferError>>) -> PathBuf {
    tokio::time::timeout(WAIT, task).await.expect("download hung").unwrap().unwrap()
}

async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

#[tokio::test]
async fn limit_holds_total_speed() {
    let server = TestServer::start().await;
    let a = pattern_bytes(MIB, 41);
    let b = pattern_bytes(MIB, 42);
    let url_a = server.add_file("/a.bin", a.clone(), Behaviour::default());
    let url_b = server.add_file("/b.bin", b.clone(), Behaviour::default());
    let dir = temp_dir("total");
    let (target_a, target_b) = (dir.join("a.bin"), dir.join("b.bin"));
    let limiter = Limiter::unlimited();
    limiter.set_limit(Some(512 * KIB as u64));

    let started = Instant::now();
    let one = spawn_download(request(&url_a, &target_a), Arc::new(CountingSink::default()), limiter.clone());
    let two = spawn_download(request(&url_b, &target_b), Arc::new(CountingSink::default()), limiter.clone());
    finish(one).await;
    finish(two).await;
    let took = started.elapsed().as_secs_f64();

    // 2 MiB at 512 KiB/s is 4 s. The lower bound is the point; the upper only catches a hang.
    assert!(took >= 3.2, "limit not held: two 1 MiB downloads took {took:.2}s");
    assert!(took < HANG_GUARD.as_secs_f64(), "took {took:.2}s");
    assert_eq!(std::fs::read(&target_a).unwrap(), a);
    assert_eq!(std::fs::read(&target_b).unwrap(), b);
}

#[tokio::test]
async fn pause_trickles_and_resume_recovers() {
    let server = TestServer::start().await;
    let len = MIB;
    let data = pattern_bytes(len, 43);
    // Throttled server so the download is certainly still running when the pause arrives.
    let b = Behaviour { throttle_bps: Some(400_000), ..Behaviour::default() };
    let url = server.add_file("/pause.bin", data.clone(), b);
    let target = temp_dir("pause").join("pause.bin");
    let sink = Arc::new(CountingSink::default());
    let limiter = Limiter::unlimited();
    let task = spawn_download(request(&url, &target), sink.clone(), limiter.clone());

    wait_for("first bytes", || sink.bytes() >= 64 * KIB as u64).await;
    limiter.set_paused(true);
    // Pieces already taken still drain into the disk writer; wait until that has stopped.
    tokio::time::timeout(WAIT, async {
        loop {
            let start = sink.bytes();
            tokio::time::sleep(SETTLE_WINDOW).await;
            if sink.bytes() - start <= SETTLE_MAX_BYTES {
                break;
            }
        }
    })
    .await
    .expect("byte counter never settled after pausing");
    let before = sink.bytes();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let moved = sink.bytes() - before;
    assert!(moved < 30 * KIB as u64, "paused download still moved {moved} bytes in 1 s");
    assert!(!task.is_finished(), "paused download must not finish");

    limiter.set_paused(false);
    let path = finish(task).await;
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert_eq!(sink.bytes(), len as u64);
}

#[tokio::test]
async fn unlimited_take_returns_at_once() {
    let limiter = Limiter::unlimited();
    let started = Instant::now();
    for _ in 0..1000 {
        limiter.take(READ_BLOCK).await;
    }
    assert!(started.elapsed() < HANG_GUARD);
}

#[tokio::test]
async fn lifting_the_limit_frees_a_waiter_that_sleeps_on_the_old_rate() {
    let limiter = Limiter::unlimited();
    // One byte per second: a block would take hours at this rate.
    limiter.set_limit(Some(1));
    let waiter = {
        let limiter = limiter.clone();
        tokio::spawn(async move { limiter.take(READ_BLOCK).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiter.is_finished());

    limiter.set_limit(None);
    tokio::time::timeout(HANG_GUARD, waiter).await.expect("waiter kept its old wait").unwrap();
}

#[tokio::test]
async fn raising_the_limit_speeds_up_a_waiter() {
    let limiter = Limiter::unlimited();
    limiter.set_limit(Some(1));
    let waiter = {
        let limiter = limiter.clone();
        tokio::spawn(async move { limiter.take(READ_BLOCK).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = Instant::now();
    limiter.set_limit(Some(READ_BLOCK as u64 * 4));
    tokio::time::timeout(HANG_GUARD, waiter).await.expect("waiter kept its old wait").unwrap();
    assert!(started.elapsed() < HANG_GUARD);
}

#[tokio::test]
async fn pausing_overrides_a_high_limit_and_resuming_restores_it() {
    let limiter = Limiter::unlimited();
    // Pause first: a bucket that saved up tokens at the high rate keeps up to one block of
    // them when the rate drops (by design), and under load that would race this test.
    limiter.set_paused(true);
    limiter.set_limit(Some(100 * MIB as u64));
    // An empty bucket at the trickle rate needs 16 KiB / 10 KiB/s to afford one block.
    let started = Instant::now();
    limiter.take(READ_BLOCK).await;
    let waited = started.elapsed().as_secs_f64();
    let expected = READ_BLOCK as f64 / PAUSE_TRICKLE_BPS as f64;
    assert!(waited >= expected * 0.8, "paused take returned after {waited:.2}s");

    limiter.set_paused(false);
    let started = Instant::now();
    for _ in 0..50 {
        limiter.take(READ_BLOCK).await;
    }
    // 800 KiB at 100 MiB/s is instant; the guard only catches the trickle rate lingering.
    assert!(started.elapsed() < HANG_GUARD);
}

#[tokio::test]
async fn request_larger_than_the_bucket_is_served_in_pieces() {
    let limiter = Limiter::unlimited();
    let rate = 2 * MIB as u64;
    limiter.set_limit(Some(rate));
    let started = Instant::now();
    tokio::time::timeout(HANG_GUARD, limiter.take(3 * MIB)).await.expect("deadlocked");
    let took = started.elapsed().as_secs_f64();
    // 3 MiB at 2 MiB/s is 1.5 s.
    assert!(took >= 1.2, "limit not held: took {took:.2}s");
}
