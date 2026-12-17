//! The deep scan's walk, off the engine task: the given page is read, then the pages it
//! links to, level by level as `walk_step` allows, each with the page scan's plugin,
//! client and limits. Every page read is reported at once (its new file links and the
//! progress), so a scan that is stopped keeps what it found; the end is reported once.

use std::panic::AssertUnwindSafe;

use ferrofetch_shared::links::{walk_step, WalkRules, WalkSeen};
use ferrofetch_shared::{LinkId, ScanProgress};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::FutureExt;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::actor::Actor;
use super::checks::{context_for, send, Tools, CRAWL_NOT_STARTED, CRAWL_PANICKED};
use super::Internal;
use crate::plugins::{PageLinks, ProxyRoute};

/// One deep scan to run.
pub(super) struct Walk {
    pub link: LinkId,
    pub gen: u64,
    pub start: Url,
    pub rules: WalkRules,
    pub stop: CancellationToken,
}

/// Why a walk ended before it had read every page it could follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WalkStop {
    /// The page budget (this many pages) was used up.
    PageBudget(usize),
    /// The user stopped it.
    Cancelled,
}

/// How a walk went, for its notice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WalkSummary {
    pub pages_read: u32,
    /// Pages after the given one that could not be read (an error, a time limit).
    pub failed_pages: u32,
    pub files_found: u32,
    pub stop: Option<WalkStop>,
}

/// One page read: where, at which level, and its links (`None`: not a page to read).
type Read = (Url, u8, Result<Option<PageLinks>, String>);

impl Actor {
    pub(super) fn spawn_walk(&self, walk: Walk) {
        let tools = self.tools();
        self.spawn(run_walk(tools, walk));
    }
}

async fn run_walk(tools: Tools, walk: Walk) {
    let Walk { link, gen, start, rules, stop } = walk;
    // One way out for every page of the scan. With a proxy switched on and none usable
    // the scan fails before anything is sent; it never goes out directly instead.
    let route = match tools.clients.pick_route().await {
        Ok(route) => route,
        Err(reason) => {
            return send(&tools.report, Internal::DeepScanned { link, gen, result: Err(reason.to_string()) });
        }
    };
    let mut seen = WalkSeen::starting_at(&start);
    let mut summary = WalkSummary::default();
    let mut reading = FuturesUnordered::new();
    reading.push(read(&tools, &route, start, 0));
    loop {
        let (page, level, result) = tokio::select! {
            // Checked first: a stop ends the walk even while pages keep arriving. The
            // reads still under way are dropped, which ends their requests.
            biased;
            () = stop.cancelled() => {
                summary.stop = Some(WalkStop::Cancelled);
                break;
            }
            next = reading.next() => match next {
                Some(read) => read,
                None => break,
            },
        };
        let files = match result {
            Ok(Some(links)) => {
                summary.pages_read += 1;
                let step = walk_step(&rules, &mut seen, level, &links.files, &links.pages);
                if step.budget_hit {
                    summary.stop = Some(WalkStop::PageBudget(rules.max_pages()));
                }
                for next in step.pages {
                    reading.push(read(&tools, &route, next, level + 1));
                }
                summary.files_found += count(step.files.len());
                step.files
            }
            // Not a web page (a file, or a link no plugin reads as a page): not followed.
            Ok(None) => Vec::new(),
            // The given page is the scan: unreadable, the scan fails as a page scan does.
            Err(reason) if level == 0 => {
                return send(&tools.report, Internal::DeepScanned { link, gen, result: Err(reason) });
            }
            Err(_) => {
                summary.failed_pages += 1;
                Vec::new()
            }
        };
        let progress = ScanProgress {
            pages_read: summary.pages_read,
            pages_waiting: count(reading.len()),
            files_found: summary.files_found,
        };
        send(&tools.report, Internal::DeepPage { link, gen, page, files, progress });
    }
    send(&tools.report, Internal::DeepScanned { link, gen, result: Ok(summary) });
}

/// Reads `page` within the checks' limits (at once and per host), as a crawl does.
async fn read(tools: &Tools, route: &(reqwest::Client, ProxyRoute), page: Url, level: u8) -> Read {
    let result = async {
        // A link no plugin takes is not read; it is no page of this scan.
        let Some(plugin) = tools.registry.find(&page) else { return Ok(None) };
        let cx = context_for(tools, &page, route.clone()).await;
        // A plugin that panics must still end its page, or the walk would wait for good.
        let reading = AssertUnwindSafe(plugin.read_page(&cx, &page)).catch_unwind();
        match tools.checker.limited(&page, reading).await {
            Some(Ok(Ok(found))) => Ok(found),
            Some(Ok(Err(e))) => Err(e.to_string()),
            Some(Err(_)) => Err(CRAWL_PANICKED.to_string()),
            None => Err(CRAWL_NOT_STARTED.to_string()),
        }
    }
    .await;
    (page, level, result)
}

/// A count for progress; a scan reads far fewer than `u32::MAX` of anything.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
