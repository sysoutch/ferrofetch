//! Online checks of many links at once, polite to each host: a few checks in all, and
//! only a few per host, since hosts throttle or ban clients that probe them in bursts.
//! Crawling a page the Grabber replaces by its links (a video page) is such a probe
//! too, and takes the same places (`limited`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;

use ferrofetch_shared::Availability;
use tokio::sync::Notify;
use url::Url;

use crate::plugins::{CheckResult, PluginContext, Registry};
use crate::transfer::{checksum_from_url, file_name_from_response};

/// Runs link checks within a total limit and a per-host limit. The limits can change
/// while checks run (`set_limits`): there is only ever one set of places, so every
/// check and page fetch, running or waiting, counts against the same limits.
pub struct Checker {
    places: Mutex<Places>,
    /// Woken whenever a place is freed or the limits change.
    changed: Notify,
}

struct Places {
    parallel: usize,
    per_host: usize,
    in_use: usize,
    /// Places taken per host; a host leaves the map when its last place is freed, so
    /// the map does not grow with every host ever checked.
    hosts: HashMap<String, usize>,
}

impl Checker {
    /// `parallel` checks at once in all, `per_host` of them for the same host. Zero is
    /// read as one, or no check would ever run.
    pub fn new(parallel: usize, per_host: usize) -> Checker {
        Checker {
            places: Mutex::new(Places { parallel: parallel.max(1), per_host: per_host.max(1), in_use: 0, hosts: HashMap::new() }),
            changed: Notify::new(),
        }
    }

    /// New limits for every place taken from now on, by waiting work too. Places
    /// already taken stay until their work ends; no new one is given while more are
    /// taken than the new limits allow.
    pub fn set_limits(&self, parallel: usize, per_host: usize) {
        {
            let mut places = lock(&self.places);
            places.parallel = parallel.max(1);
            places.per_host = per_host.max(1);
        }
        self.changed.notify_waiters();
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
    /// Always `Some`; kept an `Option` so callers need not change if places can ever
    /// be refused.
    pub async fn limited<F: Future>(&self, url: &Url, work: F) -> Option<F::Output> {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let _place = self.place(host).await;
        Some(work.await)
    }

    /// Both places at once, or none: work waiting for its host holds no place in all,
    /// so one busy host never blocks checks of every other.
    async fn place(&self, host: String) -> Place<'_> {
        loop {
            // Registered before looking, so a place freed in between is not missed.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut places = lock(&self.places);
                let on_host = places.hosts.get(&host).copied().unwrap_or(0);
                if places.in_use < places.parallel && on_host < places.per_host {
                    places.in_use += 1;
                    *places.hosts.entry(host.clone()).or_default() += 1;
                    return Place { checker: self, host };
                }
            }
            changed.await;
        }
    }

    /// Places taken now.
    #[cfg(test)]
    fn in_use(&self) -> usize {
        lock(&self.places).in_use
    }

    /// No place taken and no host remembered.
    #[cfg(test)]
    fn idle(&self) -> bool {
        let places = lock(&self.places);
        places.in_use == 0 && places.hosts.is_empty()
    }
}

/// Work's place in all and with its host; leaving frees both and forgets an idle host.
struct Place<'a> {
    checker: &'a Checker,
    host: String,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        {
            let mut places = lock(&self.checker.places);
            places.in_use = places.in_use.saturating_sub(1);
            if let Some(n) = places.hosts.get_mut(&self.host) {
                *n -= 1;
                if *n == 0 {
                    places.hosts.remove(&self.host);
                }
            }
        }
        self.checker.changed.notify_waiters();
    }
}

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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn url(host: &str) -> Url {
        Url::parse(&format!("http://{host}/x")).unwrap()
    }

    /// Runs `n` pieces of work on `host`s at once, each holding its place for a moment,
    /// and returns the most that ran together.
    async fn most_at_once(checker: &Checker, hosts: &[&str]) -> usize {
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let work = hosts.iter().map(|h| {
            let u = url(h);
            let (now, most) = (&now, &most);
            async move {
                checker
                    .limited(&u, async {
                        let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(n, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        now.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
            }
        });
        futures::future::join_all(work).await;
        most.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn the_limits_hold_in_all_and_per_host() {
        let checker = Checker::new(3, 1);
        assert_eq!(most_at_once(&checker, &["a", "a", "a", "a"]).await, 1);
        assert_eq!(most_at_once(&checker, &["a", "b", "c", "d", "e"]).await, 3);
        assert!(checker.idle(), "idle hosts are forgotten");
    }

    #[tokio::test]
    async fn new_limits_apply_in_place_to_waiting_and_later_work() {
        let checker = Arc::new(Checker::new(4, 4));
        let held = Arc::new(tokio::sync::Semaphore::new(0));
        // Four places taken and held; a fifth waits.
        let mut running = Vec::new();
        for _ in 0..5 {
            let (c, h) = (checker.clone(), held.clone());
            running.push(tokio::spawn(async move {
                c.limited(&url("a"), async { h.acquire().await.unwrap().forget() }).await;
            }));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(checker.in_use(), 4);
        checker.set_limits(1, 1);
        // The four end as they are; the waiting one starts only once all have ended.
        held.add_permits(4);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(checker.in_use(), 1);
        held.add_permits(1);
        for r in running {
            r.await.unwrap();
        }
        assert_eq!(most_at_once(&checker, &["a", "b", "c"]).await, 1);
        // Raised again: waiting work is let in at once.
        checker.set_limits(2, 2);
        assert_eq!(most_at_once(&checker, &["a", "b", "c"]).await, 2);
    }
}
