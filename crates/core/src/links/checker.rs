//! Online checks of many links at once, polite to each host: a few checks in all, and
//! only a few per host, since hosts throttle or ban clients that probe them in bursts.
//! Crawling a page the Grabber replaces by its links (a video page) is such a probe
//! too, and takes the same places (`limited`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use ferrofetch_shared::Availability;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

use crate::plugins::{CheckResult, PluginContext, Registry};
use crate::transfer::{checksum_from_url, file_name_from_response};

/// Runs link checks within a total limit and a per-host limit.
pub struct Checker {
    total: Semaphore,
    per_host: usize,
    /// One semaphore per host with checks running or waiting; removed when the last
    /// one is done, so the map does not grow with every host ever checked.
    hosts: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl Checker {
    /// `parallel` checks at once in all, `per_host` of them for the same host. Zero is
    /// read as one, or no check would ever run.
    pub fn new(parallel: usize, per_host: usize) -> Checker {
        Checker {
            total: Semaphore::new(parallel.max(1)),
            per_host: per_host.max(1),
            hosts: Mutex::new(HashMap::new()),
        }
    }

    /// Checks `url` with the plugin for it. Never fails: a link no plugin handles is
    /// `Unsupported` at once, and a check that goes wrong is `Unknown`, both named after
    /// the URL.
    pub async fn check(&self, registry: &Registry, cx: &PluginContext, url: &Url) -> CheckResult {
        let Some(plugin) = registry.find(url) else {
            return from_url(url, Availability::Unsupported);
        };
        match self.limited(url, plugin.check(cx, url)).await {
            Some(Ok(result)) => result,
            Some(Err(_)) | None => from_url(url, Availability::Unknown),
        }
    }

    /// Runs `work` for `url` once a place in all and one with `url`'s host are free.
    /// `None` only if the places can no longer be had, which this type never causes.
    pub async fn limited<F: Future>(&self, url: &Url, work: F) -> Option<F::Output> {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        // The host's slot first: a check waiting for its host must not hold one of the
        // total slots, or one busy host would block checks of every other.
        let _host_slot = self.host_slot(host).await;
        // Only fails once the semaphore is closed, which this type never does.
        let _total_slot = self.total.acquire().await.ok()?;
        Some(work.await)
    }

    async fn host_slot(&self, host: String) -> HostSlot<'_> {
        let semaphore = {
            let mut hosts = lock(&self.hosts);
            hosts.entry(host.clone()).or_insert_with(|| Arc::new(Semaphore::new(self.per_host))).clone()
        };
        // The guard exists before the wait, so a check dropped while waiting still
        // cleans the map up.
        let mut slot = HostSlot { checker: self, host, semaphore, permit: None };
        slot.permit = slot.semaphore.clone().acquire_owned().await.ok();
        slot
    }
}

/// A check's place with its host; leaving frees it and forgets an idle host.
struct HostSlot<'a> {
    checker: &'a Checker,
    host: String,
    semaphore: Arc<Semaphore>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for HostSlot<'_> {
    fn drop(&mut self) {
        self.permit.take();
        let mut hosts = lock(&self.checker.hosts);
        // Two references left: the map's and this one. Nobody else uses or waits for it.
        // Checked under the lock, which every new user takes before cloning.
        if Arc::strong_count(&self.semaphore) == IDLE_REFERENCES {
            hosts.remove(&self.host);
        }
    }
}

/// References to a host's semaphore when only the map and the leaving check hold it.
const IDLE_REFERENCES: usize = 2;

fn from_url(url: &Url, availability: Availability) -> CheckResult {
    CheckResult {
        name: file_name_from_response(url, None),
        size: None,
        availability,
        resumable: None,
        checksum: checksum_from_url(url),
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_hosts_are_forgotten() {
        let checker = Checker::new(2, 1);
        {
            let _a = checker.host_slot("a".into()).await;
            assert_eq!(lock(&checker.hosts).len(), 1);
        }
        assert!(lock(&checker.hosts).is_empty());
    }
}
