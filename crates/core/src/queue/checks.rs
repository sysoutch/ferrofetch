//! The work behind the grabber that must not run on the engine task: online checks of
//! new links, reading a page for file links, and crawling a page that is replaced by
//! what it holds (a video page by its parts). Each runs in its own task and reports
//! back with the generation it was started with, so a report for a link that was checked
//! again, removed or changed meanwhile is recognised and dropped.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_shared::{Availability, LinkId, Settings};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::FutureExt;
use tokio::sync::mpsc::WeakUnboundedSender;
use url::Url;

use super::actor::Actor;
use super::{Clients, Internal, Msg};
use crate::constants::CHECK_REPORT_MS;
use crate::links::Checker;
use crate::plugins::{CheckResult, Crawled, HostPlugin, PluginContext, ProxyRoute, Registry};
use crate::storage::{lookup_login, SecretStore};
use crate::transfer::{checksum_from_url, file_name_from_response};

/// Why a page has no links when its plugin panicked while reading it.
pub(super) const CRAWL_PANICKED: &str = "Reading the page stopped unexpectedly";
/// Why a page has no links when no place to read it could be had (never expected).
pub(super) const CRAWL_NOT_STARTED: &str = "Reading the page could not be started";

/// One ended check.
pub(crate) struct CheckReport {
    pub link: LinkId,
    pub gen: u64,
    pub result: CheckResult,
}

/// What a check task needs from the engine, taken when it is started.
pub(super) struct Tools {
    pub checker: Arc<Checker>,
    pub registry: Arc<Registry>,
    pub clients: Arc<Clients>,
    settings: Arc<Settings>,
    secrets: Arc<dyn SecretStore>,
    pub report: WeakUnboundedSender<Msg>,
}

impl Actor {
    /// Starts what each `(link, generation, url)` needs: a page its plugin `expands` is
    /// crawled for the links that replace it, any other link is checked.
    pub(super) fn start_checks(&self, items: Vec<(LinkId, u64, Url)>) {
        let (pages, files): (Vec<_>, Vec<_>) =
            items.into_iter().partition(|(_, _, url)| self.expands(url));
        for (link, gen, url) in pages {
            self.spawn_expand(link, gen, url);
        }
        self.spawn_checks(files);
    }

    /// Whether `url`'s plugin takes it as a page to crawl, not a file to check.
    fn expands(&self, url: &Url) -> bool {
        self.registry.find(url).is_some_and(|p| p.expands(url))
    }

    /// Checks each `(link, generation, url)` in one task, within the checker's limits.
    pub(super) fn spawn_checks(&self, items: Vec<(LinkId, u64, Url)>) {
        if items.is_empty() {
            return;
        }
        let tools = self.tools();
        self.spawn(run_checks(items, tools));
    }

    /// Reads the page `url` for file links with its plugin.
    pub(super) fn spawn_scan(&self, link: LinkId, gen: u64, url: Url) {
        let tools = self.tools();
        self.spawn(async move {
            let found = scan(&tools, &url).await;
            send(&tools.report, Internal::Scanned { link, gen, found });
        });
    }

    /// Crawls the page `url`, which its plugin `expands`, for the links (and the name)
    /// that replace it; see `on_expanded`.
    pub(super) fn spawn_expand(&self, link: LinkId, gen: u64, url: Url) {
        let tools = self.tools();
        self.spawn(async move {
            let found = expand(&tools, &url).await;
            send(&tools.report, Internal::Expanded { link, gen, found });
        });
    }

    pub(super) fn tools(&self) -> Tools {
        Tools {
            checker: self.grabber.checker.clone(),
            registry: self.registry.clone(),
            clients: self.clients.clone(),
            settings: self.settings.clone(),
            secrets: self.secrets.clone(),
            report: self.me.clone(),
        }
    }
}

async fn run_checks(items: Vec<(LinkId, u64, Url)>, tools: Tools) {
    let hosts: HashSet<String> = items.iter().filter_map(|(_, _, u)| u.host_str().map(str::to_string)).collect();
    let logins = logins_for(&tools, hosts).await;
    let (client, proxy) = match tools.clients.pick_route().await {
        Ok(picked) => picked,
        Err(reason) => {
            // No check goes out without the proxy the user switched on: the links stay
            // of unknown availability, and one warning says why.
            let reports = items.iter().map(|(link, gen, url)| CheckReport { link: *link, gen: *gen, result: unknown(url) });
            send(&tools.report, Internal::Checked(reports.collect()));
            send(&tools.report, Internal::Warned(format!("The links could not be checked. {reason}")));
            return;
        }
    };
    let mut running: FuturesUnordered<_> = items
        .into_iter()
        .map(|(link, gen, url)| {
            let cx = PluginContext {
                client: client.clone(),
                basic_auth: url.host_str().and_then(|h| logins.get(h)).cloned(),
                download: None,
                proxy: proxy.clone(),
            };
            let (checker, registry) = (tools.checker.clone(), tools.registry.clone());
            async move {
                // A plugin that panics must still end the check, or the link would show
                // "checking" for good.
                let result = AssertUnwindSafe(checker.check(&registry, &cx, &url))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| unknown(&url));
                CheckReport { link, gen, result }
            }
        })
        .collect();
    let mut ended = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_millis(CHECK_REPORT_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            next = running.next() => match next {
                Some(report) => ended.push(report),
                None => break,
            },
            _ = tick.tick() => {
                if !ended.is_empty() {
                    send(&tools.report, Internal::Checked(std::mem::take(&mut ended)));
                }
            }
        }
    }
    if !ended.is_empty() {
        send(&tools.report, Internal::Checked(ended));
    }
}

/// The page's file links, or why they could not be read.
async fn scan(tools: &Tools, url: &Url) -> Result<Vec<Url>, String> {
    let (plugin, cx) = plugin_for(tools, url).await?;
    match AssertUnwindSafe(plugin.crawl(&cx, url)).catch_unwind().await {
        Ok(Ok(found)) => Ok(found),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(CRAWL_PANICKED.into()),
    }
}

/// The links behind a page added to the Grabber and the name the page gives them, or
/// why they could not be read.
async fn expand(tools: &Tools, url: &Url) -> Result<Crawled, String> {
    let (plugin, cx) = plugin_for(tools, url).await?;
    // Within the checks' limits: pasting many video pages must not start the tool for
    // all of them at once.
    let crawl = AssertUnwindSafe(plugin.crawl_named(&cx, url)).catch_unwind();
    match tools.checker.limited(url, crawl).await {
        Some(Ok(Ok(found))) => Ok(found),
        Some(Ok(Err(e))) => Err(e.to_string()),
        Some(Err(_)) => Err(CRAWL_PANICKED.into()),
        None => Err(CRAWL_NOT_STARTED.into()),
    }
}

/// The plugin for `url` and what it is lent for one call: the current client and the
/// stored login for the link's host.
async fn plugin_for(
    tools: &Tools,
    url: &Url,
) -> Result<(Arc<dyn HostPlugin>, PluginContext), String> {
    let Some(plugin) = tools.registry.find(url) else {
        return Err(format!("This type of link is not supported ({}://)", url.scheme()));
    };
    let route = tools.clients.pick_route().await.map_err(str::to_string)?;
    Ok((plugin, context_for(tools, url, route).await))
}

/// What a plugin is lent for one call about `url` going out by `route`: the route's
/// client and the stored login for the link's host.
pub(super) async fn context_for(tools: &Tools, url: &Url, route: (reqwest::Client, ProxyRoute)) -> PluginContext {
    let host = url.host_str().unwrap_or_default().to_string();
    let logins = logins_for(tools, HashSet::from([host.clone()])).await;
    let (client, proxy) = route;
    PluginContext { client, basic_auth: logins.get(&host).cloned(), download: None, proxy }
}

/// Stored logins for the hosts that have one. The credential store may block, so it is
/// read off the runtime, once for all hosts of a paste.
async fn logins_for(tools: &Tools, hosts: HashSet<String>) -> HashMap<String, (String, String)> {
    let (settings, secrets) = (tools.settings.clone(), tools.secrets.clone());
    tokio::task::spawn_blocking(move || {
        hosts
            .into_iter()
            .filter_map(|h| lookup_login(&settings, secrets.as_ref(), &h).map(|login| (h, login)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// What is known without an answer: the name in the URL.
fn unknown(url: &Url) -> CheckResult {
    CheckResult {
        name: file_name_from_response(url, None),
        size: None,
        availability: Availability::Unknown,
        resumable: None,
        checksum: checksum_from_url(url),
    }
}

pub(super) fn send(report: &WeakUnboundedSender<Msg>, msg: Internal) {
    if let Some(tx) = report.upgrade() {
        let _ = tx.send(Msg::Internal(msg));
    }
}
