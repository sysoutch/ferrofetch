//! Whole-download retries: when a transfer fails for a reason that may pass, wait and
//! run it again (it resumes from the `.part` when it can).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::StatusCode;
use tokio_util::sync::CancellationToken;

use super::download::{run_download, DownloadRequest, ProgressSink};
use crate::constants::{RETRY_BASE_SECS, RETRY_MAX_SECS, TEST_RETRY_BASE_MS};
use crate::error::TransferError;
use crate::throttle::Limiter;

/// How often and how patiently a failed download is tried again.
#[derive(Clone, Debug)]
pub struct RetryPolicy {
    /// Retries after the first attempt: `2` means at most three attempts in all.
    pub max_retries: u32,
    base: Duration,
    cap: Duration,
}

impl RetryPolicy {
    /// The real waits: 2 s, 4 s, 8 s ... up to 60 s.
    pub fn new(max_retries: u32) -> Self {
        RetryPolicy {
            max_retries,
            base: Duration::from_secs(RETRY_BASE_SECS),
            cap: Duration::from_secs(RETRY_MAX_SECS),
        }
    }

    /// Same doubling and cap ratio, scaled down so tests wait milliseconds.
    pub fn for_tests(max_retries: u32) -> Self {
        Self::with_base_ms(max_retries, TEST_RETRY_BASE_MS)
    }

    /// The real doubling and cap ratio from a first wait of `base_ms` milliseconds.
    pub fn with_base_ms(max_retries: u32, base_ms: u64) -> Self {
        let base = Duration::from_millis(base_ms);
        RetryPolicy { max_retries, base, cap: base * (RETRY_MAX_SECS / RETRY_BASE_SECS) as u32 }
    }

    /// Wait before retry number `attempt` (0 for the first retry): `min(base * 2^attempt, cap)`.
    pub fn wait(&self, attempt: u32) -> Duration {
        // `checked_shl` fails from 32 up; the saturated factor then runs into the cap.
        let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
        self.base.saturating_mul(factor).min(self.cap)
    }
}

/// Failures that may pass by themselves: network trouble, a timeout, throttling or a
/// server error. Everything else (disk, a changed or corrupt file, the user's cancel,
/// other 4xx) would fail the same way again.
pub fn is_retryable(e: &TransferError) -> bool {
    match e {
        TransferError::Network(_) => true,
        TransferError::Http(code) => {
            *code == StatusCode::REQUEST_TIMEOUT
                || *code == StatusCode::TOO_MANY_REQUESTS
                || StatusCode::from_u16(*code).is_ok_and(|s| s.is_server_error())
        }
        TransferError::Disk(_)
        | TransferError::Changed
        | TransferError::Checksum
        | TransferError::Cancelled
        | TransferError::Unsupported(_)
        | TransferError::Host(_)
        // Only a change of the settings makes a proxy usable.
        | TransferError::Proxy(_)
        | TransferError::Internal(_) => false,
    }
}

/// Each attempt reports its progress from zero, counting bytes a resume found already on
/// disk. This forwards only bytes beyond the most any attempt reached, so a retry that
/// resumes does not make the total count the same bytes twice.
struct AttemptSink {
    inner: Arc<dyn ProgressSink>,
    /// (bytes reported by the current attempt, most reported by any attempt).
    counts: Mutex<(u64, u64)>,
}

impl AttemptSink {
    fn next_attempt(&self) {
        self.counts.lock().unwrap().0 = 0;
    }
}

impl ProgressSink for AttemptSink {
    fn add(&self, bytes: u64) {
        let fresh = {
            let mut c = self.counts.lock().unwrap();
            c.0 += bytes;
            let fresh = c.0.saturating_sub(c.1);
            c.1 = c.1.max(c.0);
            fresh
        };
        if fresh > 0 {
            self.inner.add(fresh);
        }
    }
    /// The attempt's whole count: like `add`, only what goes beyond the most any attempt
    /// reached is passed on, so a count reported as a figure is never lost or doubled.
    fn set_loaded(&self, bytes: u64) {
        let fresh = {
            let mut c = self.counts.lock().unwrap();
            c.0 = bytes;
            let fresh = c.0.saturating_sub(c.1);
            c.1 = c.1.max(c.0);
            fresh
        };
        if fresh > 0 {
            self.inner.add(fresh);
        }
    }
    fn set_total(&self, total: Option<u64>) {
        self.inner.set_total(total);
    }
    fn set_connections(&self, n: u8) {
        self.inner.set_connections(n);
    }
}

/// `run_download`, tried again after a retryable failure, up to `policy.max_retries` times.
/// `on_wait` is told the whole seconds about to be waited, for the "retrying in 8 s" row.
/// A cancel during the wait ends it at once with `Cancelled`.
pub async fn run_with_retries(
    client: &reqwest::Client,
    req: DownloadRequest,
    sink: Arc<dyn ProgressSink>,
    limiter: Arc<Limiter>,
    cancel: CancellationToken,
    policy: RetryPolicy,
    on_wait: impl Fn(u32),
) -> Result<PathBuf, TransferError> {
    let sink = Arc::new(AttemptSink { inner: sink, counts: Mutex::new((0, 0)) });
    let mut attempt = 0;
    loop {
        sink.next_attempt();
        let result =
            run_download(client, req.clone(), sink.clone(), limiter.clone(), cancel.clone()).await;
        let error = match result {
            Ok(path) => return Ok(path),
            Err(e) => e,
        };
        if attempt >= policy.max_retries || !is_retryable(&error) {
            return Err(error);
        }
        let wait = policy.wait(attempt);
        on_wait(u32::try_from(wait.as_secs()).unwrap_or(u32::MAX));
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        }
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_then_cap_without_overflow() {
        let p = RetryPolicy::new(5);
        let secs: Vec<u64> = (0..7).map(|a| p.wait(a).as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(p.wait(31).as_secs(), RETRY_MAX_SECS);
        assert_eq!(p.wait(500).as_secs(), RETRY_MAX_SECS);
    }

    #[test]
    fn classifies_errors() {
        for code in [408, 429, 500, 503, 599] {
            assert!(is_retryable(&TransferError::Http(code)), "{code}");
        }
        for code in [400, 401, 403, 404, 416] {
            assert!(!is_retryable(&TransferError::Http(code)), "{code}");
        }
        assert!(is_retryable(&TransferError::Network("x".into())));
        for e in [
            TransferError::Disk("x".into()),
            TransferError::Changed,
            TransferError::Checksum,
            TransferError::Cancelled,
        ] {
            assert!(!is_retryable(&e));
        }
    }

    #[derive(Default)]
    struct Total(Mutex<u64>);
    impl ProgressSink for Total {
        fn add(&self, b: u64) {
            *self.0.lock().unwrap() += b;
        }
        fn set_total(&self, _: Option<u64>) {}
        fn set_connections(&self, _: u8) {}
    }

    #[test]
    fn resumed_attempt_does_not_double_count() {
        let total = Arc::new(Total::default());
        let sink = AttemptSink { inner: total.clone(), counts: Mutex::new((0, 0)) };
        sink.add(100); // first attempt reaches 100 on disk
        sink.next_attempt();
        sink.add(100); // second attempt reports the resumed 100 up front ...
        sink.add(50); // ... and then 50 new bytes
        assert_eq!(*total.0.lock().unwrap(), 150);
    }

    #[test]
    fn a_count_set_as_a_figure_is_passed_on() {
        let total = Arc::new(Total::default());
        let sink = AttemptSink { inner: total.clone(), counts: Mutex::new((0, 0)) };
        sink.set_loaded(100);
        sink.set_loaded(250);
        assert_eq!(*total.0.lock().unwrap(), 250);
        // A resumed attempt reports the bytes on disk again: nothing counts twice.
        sink.next_attempt();
        sink.set_loaded(250);
        sink.set_loaded(300);
        assert_eq!(*total.0.lock().unwrap(), 300);
    }
}
