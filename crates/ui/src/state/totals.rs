//! Figures for the status bar, computed from the stores once per progress tick (and
//! after list changes), never per link signal; and the speed history the graph draws.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use ferrofetch_shared::{LinkState, ListKind, PackageId};
use leptos::prelude::*;

use super::lists::Lists;

/// The graph shows this many seconds.
pub const GRAPH_SECONDS: usize = 60;
const MS_PER_SEC: f64 = 1000.0;
/// When no progress arrives for this long (nothing is downloading, or the engine is
/// paused), a sample of the current total is added so the graph keeps moving on.
const IDLE_SAMPLE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub speed_bps: u64,
    pub running: usize,
    pub queued: usize,
    pub bytes_left: u64,
    /// Downloads-list links stopped by hand, which `start` would queue again.
    pub stopped: usize,
    /// `None` while nothing moves.
    pub eta_secs: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// `performance.now()` milliseconds.
    pub at_ms: f64,
    pub speed_bps: u64,
}

#[derive(Clone, Copy)]
pub struct TotalsStore {
    pub totals: RwSignal<Totals>,
    /// Oldest first; covers the last `GRAPH_SECONDS`.
    pub history: RwSignal<VecDeque<Sample>>,
}

impl TotalsStore {
    pub fn new() -> Self {
        Self {
            totals: RwSignal::new(Totals::default()),
            history: RwSignal::new(VecDeque::new()),
        }
    }

    /// Recomputes the totals; with `sample`, also records the speed for the graph.
    pub fn recompute(&self, lists: &Lists, sample: bool) {
        let totals = compute(lists);
        if self.totals.with_untracked(|t| *t != totals) {
            self.totals.set(totals);
        }
        if sample {
            self.push_sample(totals.speed_bps);
        }
    }

    pub fn push_sample(&self, speed_bps: u64) {
        let at_ms = now_ms();
        let window_ms = GRAPH_SECONDS as f64 * MS_PER_SEC;
        self.history.update(|h| {
            h.push_back(Sample { at_ms, speed_bps });
            while h.front().is_some_and(|s| at_ms - s.at_ms > window_ms) {
                h.pop_front();
            }
        });
    }

    /// Keeps the graph moving while no progress arrives. Runs for the life of the page.
    pub fn start_idle_sampler(&self) {
        let store = *self;
        let idle_ms = IDLE_SAMPLE.as_secs_f64() * MS_PER_SEC;
        let _ = set_interval_with_handle(
            move || {
                let stale = store
                    .history
                    .with_untracked(|h| h.back().is_none_or(|s| now_ms() - s.at_ms >= idle_ms));
                if stale {
                    let speed = store.totals.with_untracked(|t| t.speed_bps);
                    store.push_sample(speed);
                }
            },
            IDLE_SAMPLE,
        );
    }
}

pub fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or_default()
}

/// Reads every link once, untracked: the caller decides when totals change.
fn compute(lists: &Lists) -> Totals {
    let grabber: HashSet<PackageId> = lists
        .order(ListKind::Grabber)
        .with_untracked(|o| o.iter().copied().collect());
    let mut totals = Totals::default();
    lists.links.with_untracked(|map| {
        for signal in map.values() {
            signal.with_untracked(|link| {
                if grabber.contains(&link.package_id) {
                    return;
                }
                if link.state == LinkState::Stopped {
                    totals.stopped += 1;
                }
                if !link.enabled {
                    return;
                }
                match link.state {
                    LinkState::Downloading => {
                        totals.running += 1;
                        totals.speed_bps += link.speed_bps;
                    }
                    LinkState::Queued => totals.queued += 1,
                    _ => {}
                }
                let open = matches!(
                    link.state,
                    LinkState::Queued
                        | LinkState::Downloading
                        | LinkState::Waiting { .. }
                        | LinkState::NeedsInput { .. }
                        | LinkState::Checking
                        | LinkState::Stopped
                );
                if open {
                    let size = link.size.unwrap_or(link.bytes_loaded);
                    totals.bytes_left += size.saturating_sub(link.bytes_loaded);
                }
            });
        }
    });
    totals.eta_secs = (totals.speed_bps > 0).then(|| totals.bytes_left / totals.speed_bps);
    totals
}
