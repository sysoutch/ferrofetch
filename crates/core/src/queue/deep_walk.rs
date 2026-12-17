//! The deep scan's walk, off the engine task: the given page is read, then the pages it
//! links to, level by level as `walk_step` allows, each with the page scan's plugin and
//! limits. Every page is fetched in the checks' places (the one checker all checks
//! share), and its route is chosen when its place is free, as for a check: a proxy
//! switched on meanwhile is used, and one that cannot be used ends the scan. Redirects
//! are not followed blindly: each target is judged by the same rules as a link
//! (`walk_redirect`) before it is fetched. Every page read is reported at once (its new
//! file links and the progress), so a scan that is stopped keeps what it found; the end
//! is reported once.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;

use ferrofetch_shared::links::{
    login_may_follow, walk_redirect, walk_start_redirect, walk_step, RedirectStep, WalkRules, WalkSeen,
};
use ferrofetch_shared::{LinkId, ScanProgress};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::FutureExt;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::actor::Actor;
use super::checks::{logins_for, send, Tools, CRAWL_NOT_STARTED, CRAWL_PANICKED};
use super::Internal;
use crate::links::{split_login, Login};
use crate::plugins::{PageRead, PluginContext};

/// Why the given page itself gives the scan nothing to read.
const START_NOT_HTML: &str = "it is not a web page";
const START_NOT_READ: &str = "it is not a page a deep scan reads (a video site's page, say)";
const START_MOVED_LOCAL: &str = "it redirects to an address on this computer or the local network";
const START_LOOPS: &str = "it redirects in a loop";
const TOO_MANY_REDIRECTS: &str = "it redirects too often";
const NOT_WEB_REDIRECT: &str = "it redirects to an address that is not http or https";

/// One deep scan to run.
pub(super) struct Walk {
    pub link: LinkId,
    pub gen: u64,
    pub start: Url,
    pub rules: WalkRules,
    pub stop: CancellationToken,
}

/// Why a walk ended before it had read every page it could follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WalkStop {
    /// The user stopped it.
    Cancelled,
    /// The next page could not go out the way the connection settings ask (a proxy
    /// switched on that cannot be used).
    NoRoute,
    /// The file budget (this many file links) was used up.
    FileBudget(usize),
}

/// How a walk went, for its notice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WalkSummary {
    pub pages_read: u32,
    /// Pages after the given one that could not be read (an error, a time limit, too
    /// many redirects).
    pub failed_pages: u32,
    /// Pages not read: on another site with the switch off, on a local address, or no
    /// plugin reads them as pages.
    pub skipped_pages: u32,
    /// Pages with more links than are taken from one page.
    pub pages_cut: u32,
    pub files_found: u32,
    /// The page budget (this many pages) left pages unread.
    pub page_budget: Option<usize>,
    pub stop: Option<WalkStop>,
}

/// Why one page was not read.
enum ReadError {
    /// No way out (the proxy rule): ends the scan. The reason, for a scan that read
    /// nothing yet.
    Route(String),
    /// The page itself could not be read.
    Page(String),
}

/// One address read: which, at which level, after how many redirects, and what it gave.
struct Read {
    page: Url,
    level: u8,
    hops: u8,
    result: Result<PageRead, ReadError>,
}

impl Actor {
    pub(super) fn spawn_walk(&self, walk: Walk) {
        let tools = self.tools();
        self.spawn(run_walk(tools, walk));
    }
}

async fn run_walk(tools: Tools, walk: Walk) {
    let Walk { link, gen, start, mut rules, stop } = walk;
    let fail = |reason: String| Internal::DeepScanned { link, gen, result: Err(reason) };
    let (logins, start) = HostLogins::typed_in(&start);
    let mut seen = WalkSeen::starting_at(&start);
    let mut summary = WalkSummary::default();
    let mut not_read = 0u32;
    let mut reading = FuturesUnordered::new();
    reading.push(read(&tools, &logins, start, 0, 0));
    loop {
        let Read { page, level, hops, result } = tokio::select! {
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
        let mut files = Vec::new();
        match result {
            Ok(PageRead::Links(links)) => {
                summary.pages_read += 1;
                summary.pages_cut += u32::from(links.cut);
                let step = walk_step(&rules, &mut seen, level, &links.files, &links.pages);
                if step.budget_hit {
                    summary.page_budget = Some(rules.max_pages());
                }
                for next in step.pages {
                    reading.push(read(&tools, &logins, next, level + 1, 0));
                }
                summary.files_found += count(step.files.len());
                if step.files_cut {
                    summary.stop = Some(WalkStop::FileBudget(rules.max_files()));
                }
                files = step.files;
            }
            Ok(PageRead::Redirect(target)) => {
                // Where the given page lands is the site; deeper pages keep the rule.
                let step = match level {
                    0 => walk_start_redirect(&mut rules, &mut seen, &page, &target, hops + 1),
                    _ => walk_redirect(&rules, &mut seen, &page, &target, hops + 1),
                };
                // The given page itself is the scan: if it cannot be read, nothing can.
                let failed = |reason: &str| fail(reason.into());
                match step {
                    RedirectStep::Follow => reading.push(read(&tools, &logins, target, level, hops + 1)),
                    RedirectStep::Known if level == 0 => return send(&tools.report, failed(START_LOOPS)),
                    RedirectStep::Known => {}
                    RedirectStep::Skip if level == 0 => return send(&tools.report, failed(START_MOVED_LOCAL)),
                    RedirectStep::Skip => {}
                    RedirectStep::TooFar if level == 0 => return send(&tools.report, failed(TOO_MANY_REDIRECTS)),
                    RedirectStep::NotWeb if level == 0 => return send(&tools.report, failed(NOT_WEB_REDIRECT)),
                    RedirectStep::TooFar | RedirectStep::NotWeb => summary.failed_pages += 1,
                }
            }
            // A file, not a page: not followed, and not news.
            Ok(PageRead::NotHtml) if level == 0 => return send(&tools.report, fail(START_NOT_HTML.into())),
            Ok(PageRead::NotHtml) => {}
            Ok(PageRead::NotRead) if level == 0 => return send(&tools.report, fail(START_NOT_READ.into())),
            Ok(PageRead::NotRead) => not_read += 1,
            // Nothing read yet: the scan fails as a page scan would.
            Err(ReadError::Route(reason)) if summary.pages_read == 0 => return send(&tools.report, fail(reason)),
            Err(ReadError::Route(_)) => summary.stop = Some(WalkStop::NoRoute),
            Err(ReadError::Page(reason)) if level == 0 => return send(&tools.report, fail(reason)),
            Err(ReadError::Page(_)) => summary.failed_pages += 1,
        }
        let progress = ScanProgress {
            pages_read: summary.pages_read,
            pages_waiting: count(reading.len()),
            files_found: summary.files_found,
        };
        send(&tools.report, Internal::DeepPage { link, gen, page, files, progress });
        if summary.stop.is_some() {
            break;
        }
    }
    summary.skipped_pages = count(seen.skipped()) + not_read;
    send(&tools.report, Internal::DeepScanned { link, gen, result: Ok(summary) });
}

/// Reads `page` in the checks' places (at once and per host), as a crawl does. The
/// route and the login are taken once the place is free: what holds at that moment.
async fn read(tools: &Tools, logins: &HostLogins, page: Url, level: u8, hops: u8) -> Read {
    let work = async {
        // A link no plugin takes is not read; it is no page of this scan.
        let Some(plugin) = tools.registry.find(&page) else { return Ok(PageRead::NotRead) };
        let (client, proxy) = tools.clients.pick_page_route().await.map_err(|r| ReadError::Route(r.to_string()))?;
        let basic_auth = logins.get(tools, &page).await;
        let cx = PluginContext { client, basic_auth, download: None, proxy };
        // A plugin that panics must still end its page, or the walk would wait for good.
        match AssertUnwindSafe(plugin.read_page(&cx, &page)).catch_unwind().await {
            Ok(Ok(found)) => Ok(found),
            Ok(Err(e)) => Err(ReadError::Page(e.to_string())),
            Err(_) => Err(ReadError::Page(CRAWL_PANICKED.to_string())),
        }
    };
    let result = tools.checker.limited(&page, work).await.unwrap_or_else(|| Err(ReadError::Page(CRAWL_NOT_STARTED.into())));
    Read { page, level, hops, result }
}

/// The logins a scan's pages are read with: one typed in the start link, only for pages
/// it may follow to (`login_may_follow`: the same scheme, host and port, or the upgrade
/// from http to https), else the stored login of the page's host, looked up once per
/// host per scan: the credential store may block.
struct HostLogins {
    typed: Option<TypedLogin>,
    known: tokio::sync::Mutex<HashMap<String, Option<Login>>>,
}

struct TypedLogin {
    /// The start link without its login.
    start: Url,
    login: Login,
}

impl HostLogins {
    /// For a scan of `start`; returns also `start` without its login, which is what is
    /// requested: a login left in the address would be sent a second time.
    fn typed_in(start: &Url) -> (HostLogins, Url) {
        let (clean, login) = split_login(start);
        let typed = login.map(|login| TypedLogin { start: clean.clone(), login });
        (HostLogins { typed, known: tokio::sync::Mutex::default() }, clean)
    }

    async fn get(&self, tools: &Tools, page: &Url) -> Option<Login> {
        if let Some(typed) = self.typed.as_ref().filter(|t| login_may_follow(&t.start, page)) {
            return Some(typed.login.clone());
        }
        let host = page.host_str().unwrap_or_default().to_string();
        // Held while looking up, so two pages of a new host ask the store once.
        let mut known = self.known.lock().await;
        if let Some(login) = known.get(&host) {
            return login.clone();
        }
        let login = logins_for(tools, HashSet::from([host.clone()])).await.remove(&host);
        known.insert(host, login.clone());
        login
    }
}

/// A count for progress; a scan reads far fewer than `u32::MAX` of anything.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
