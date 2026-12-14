//! The two lists as fine-grained signals: one signal per package and per link, maps of
//! them, and each list's display order. Structural changes (a link added or removed)
//! touch the maps; content changes touch only the one item's signal; progress touches
//! only the signals of the links it names.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ferrofetch_shared::view::filters::{passes, FilterCounts, FilterOff, LinkFacts};
use ferrofetch_shared::{LinkId, LinkInfo, ListKind, PackageId, PackageInfo, ProgressTick};
use indexmap::IndexMap;
use leptos::prelude::*;

use super::debug_counters;

/// A value for each list.
#[derive(Clone, Copy, Debug)]
pub struct PerList<T> {
    pub grabber: T,
    pub downloads: T,
}

impl<T: Copy> PerList<T> {
    pub fn get(&self, list: ListKind) -> T {
        match list {
            ListKind::Grabber => self.grabber,
            ListKind::Downloads => self.downloads,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Lists {
    pub packages: RwSignal<IndexMap<PackageId, RwSignal<PackageInfo>>>,
    pub links: RwSignal<HashMap<LinkId, RwSignal<LinkInfo>>>,
    /// Package order of each list, as the engine reports it.
    pub order: PerList<RwSignal<Vec<PackageId>>>,
    /// Goes up whenever a link's searchable text (name, host, URL, comment) changes.
    /// The search follows this instead of the links themselves, so a progress tick
    /// never re-runs it.
    pub search_revision: RwSignal<u64>,
    /// The Link Grabber's unticked quick filters, for this session only.
    pub filter_off: RwSignal<FilterOff>,
    /// Goes up whenever a link starts or stops passing the quick filters (a check
    /// reported it offline, say). The Grabber's rows follow this instead of the links,
    /// so neither a progress tick nor a check result that changes nothing re-runs them.
    pub filter_revision: RwSignal<u64>,
    /// What the quick filters count, over the Link Grabber's links, kept link by link
    /// (`refresh_grabber`): one link's check result changes it by that link only.
    pub grabber_counts: RwSignal<FilterCounts>,
    /// The facts each Grabber link is counted with now, to take them out again.
    grabber_facts: StoredValue<HashMap<LinkId, LinkFacts>>,
}

impl Lists {
    pub fn new() -> Self {
        Self {
            packages: RwSignal::new(IndexMap::new()),
            links: RwSignal::new(HashMap::new()),
            order: PerList {
                grabber: RwSignal::new(Vec::new()),
                downloads: RwSignal::new(Vec::new()),
            },
            search_revision: RwSignal::new(0),
            filter_off: RwSignal::new(FilterOff::default()),
            filter_revision: RwSignal::new(0),
            grabber_counts: RwSignal::new(FilterCounts::default()),
            grabber_facts: StoredValue::new(HashMap::new()),
        }
    }

    pub fn order(&self, list: ListKind) -> RwSignal<Vec<PackageId>> {
        self.order.get(list)
    }

    /// Takes over a snapshot. Items that still exist keep their signal (rows stay
    /// mounted after a resync); a signal is only written when its value changed.
    pub fn replace_all(&self, packages: Vec<PackageInfo>, links: Vec<LinkInfo>) {
        let mut old_packages = self.packages.get_untracked();
        let mut new_packages = IndexMap::with_capacity(packages.len());
        let mut grabber = Vec::new();
        let mut downloads = Vec::new();
        for info in packages {
            match info.list {
                ListKind::Grabber => grabber.push(info.id),
                ListKind::Downloads => downloads.push(info.id),
            }
            let id = info.id;
            let signal = match old_packages.shift_remove(&id) {
                Some(signal) => {
                    set_if_changed(signal, info);
                    signal
                }
                None => RwSignal::new(info),
            };
            new_packages.insert(id, signal);
        }

        let mut old_links = self.links.get_untracked();
        let mut new_links = HashMap::with_capacity(links.len());
        let mut text_changed = false;
        for info in links {
            let id = info.id;
            let signal = match old_links.remove(&id) {
                Some(signal) => {
                    text_changed |= signal.with_untracked(|old| !same_search_text(old, &info));
                    set_if_changed(signal, info);
                    signal
                }
                None => RwSignal::new(info),
            };
            new_links.insert(id, signal);
        }

        self.packages.set(new_packages);
        self.links.set(new_links);
        if text_changed {
            self.bump_search_revision();
        }
        set_if_changed(self.order.grabber, grabber);
        set_if_changed(self.order.downloads, downloads);
        dispose_later(old_packages.into_values().collect());
        dispose_later(old_links.into_values().collect());
        self.recount_grabber();
    }

    /// Counts the Grabber's links from scratch (a snapshot replaced everything).
    fn recount_grabber(&self) {
        debug_counters::full_recount();
        let mut facts = HashMap::new();
        let mut counts = FilterCounts::default();
        self.links.with_untracked(|links| {
            self.packages.with_untracked(|packages| {
                for id in self.order.grabber.get_untracked() {
                    let Some(ids) = packages
                        .get(&id)
                        .and_then(|p| p.try_with_untracked(|p| p.links.clone()))
                    else {
                        continue;
                    };
                    for link in ids {
                        if let Some(f) = links
                            .get(&link)
                            .and_then(|l| l.try_with_untracked(LinkFacts::of))
                        {
                            counts.add(&f);
                            facts.insert(link, f);
                        }
                    }
                }
            })
        });
        self.grabber_facts.set_value(facts);
        self.grabber_counts.set(counts);
    }

    /// Brings the counts up to date for `ids` only: a link counts while it exists and
    /// its package is in the Grabber. The counts signal changes once, if at all.
    fn refresh_grabber(&self, ids: impl IntoIterator<Item = LinkId>) {
        let mut changes: Vec<(Option<LinkFacts>, Option<LinkFacts>)> = Vec::new();
        self.links.with_untracked(|links| {
            self.packages.with_untracked(|packages| {
                self.grabber_facts.update_value(|stored| {
                    for id in ids {
                        let now = links.get(&id).and_then(|l| {
                            l.try_with_untracked(|l| {
                                let in_grabber = packages
                                    .get(&l.package_id)
                                    .and_then(|p| {
                                        p.try_with_untracked(|p| p.list == ListKind::Grabber)
                                    })
                                    .unwrap_or(false);
                                in_grabber.then(|| LinkFacts::of(l))
                            })
                            .flatten()
                        });
                        let before = stored.get(&id).cloned();
                        if before == now {
                            continue;
                        }
                        match &now {
                            Some(f) => stored.insert(id, f.clone()),
                            None => stored.remove(&id),
                        };
                        changes.push((before, now));
                    }
                })
            })
        });
        if changes.is_empty() {
            return;
        }
        self.grabber_counts.update(|counts| {
            for (before, now) in &changes {
                if let Some(f) = before {
                    counts.remove(f);
                }
                if let Some(f) = now {
                    counts.add(f);
                }
            }
        });
    }

    pub fn upsert_packages(&self, packages: Vec<PackageInfo>) {
        let mut added = Vec::new();
        // The links of these packages, before and after: their list may have changed.
        let mut affected: Vec<LinkId> = Vec::new();
        for info in packages {
            affected.extend(info.links.iter().copied());
            let existing = self.packages.with_untracked(|m| m.get(&info.id).copied());
            if let Some(signal) = existing {
                signal.with_untracked(|p| affected.extend(p.links.iter().copied()));
            }
            match existing {
                Some(signal) => {
                    let old_list = signal.with_untracked(|p| p.list);
                    if old_list != info.list {
                        self.order(old_list)
                            .update(|o| o.retain(|id| *id != info.id));
                        self.order(info.list).update(|o| o.push(info.id));
                    }
                    set_if_changed(signal, info);
                }
                None => added.push(info),
            }
        }
        if added.is_empty() {
            self.refresh_grabber(affected);
            return;
        }
        for info in &added {
            let order = self.order(info.list);
            if !order.with_untracked(|o| o.contains(&info.id)) {
                order.update(|o| o.push(info.id));
            }
        }
        self.packages.update(|map| {
            for info in added {
                map.insert(info.id, RwSignal::new(info));
            }
        });
        self.refresh_grabber(affected);
    }

    pub fn upsert_links(&self, links: Vec<LinkInfo>) {
        let ids: Vec<LinkId> = links.iter().map(|l| l.id).collect();
        let mut added = Vec::new();
        let mut text_changed = false;
        let mut filtered_changed = false;
        let off = self.filter_off.get_untracked();
        for info in links {
            let existing = self.links.with_untracked(|m| m.get(&info.id).copied());
            match existing {
                Some(signal) => {
                    signal.with_untracked(|old| {
                        text_changed |= !same_search_text(old, &info);
                        filtered_changed |=
                            !off.is_empty() && passes(old, &off) != passes(&info, &off);
                    });
                    set_if_changed(signal, info);
                }
                None => added.push(info),
            }
        }
        if text_changed {
            self.bump_search_revision();
        }
        if filtered_changed {
            self.filter_revision.update(|r| *r = r.wrapping_add(1));
        }
        if !added.is_empty() {
            self.links.update(|map| {
                for info in added {
                    map.insert(info.id, RwSignal::new(info));
                }
            });
        }
        self.refresh_grabber(ids);
    }

    pub fn remove(&self, packages: &[PackageId], links: &[LinkId]) {
        // The links of removed packages leave the counts too.
        let mut affected: Vec<LinkId> = links.to_vec();
        self.packages.with_untracked(|map| {
            for id in packages {
                if let Some(p) = map.get(id) {
                    p.try_with_untracked(|p| affected.extend(p.links.iter().copied()));
                }
            }
        });
        self.remove_items(packages, links);
        self.refresh_grabber(affected);
    }

    fn remove_items(&self, packages: &[PackageId], links: &[LinkId]) {
        if !packages.is_empty() {
            let gone: HashSet<PackageId> = packages.iter().copied().collect();
            let mut dropped = Vec::new();
            self.packages.update(|map| {
                for id in packages {
                    if let Some(signal) = map.shift_remove(id) {
                        dropped.push(signal);
                    }
                }
            });
            for order in [self.order.grabber, self.order.downloads] {
                if order.with_untracked(|o| o.iter().any(|id| gone.contains(id))) {
                    order.update(|o| o.retain(|id| !gone.contains(id)));
                }
            }
            dispose_later(dropped);
        }
        if !links.is_empty() {
            let mut dropped = Vec::new();
            self.links.update(|map| {
                for id in links {
                    if let Some(signal) = map.remove(id) {
                        dropped.push(signal);
                    }
                }
            });
            dispose_later(dropped);
        }
    }

    pub fn reorder(&self, list: ListKind, packages: Vec<PackageId>) {
        set_if_changed(self.order(list), packages);
    }

    /// Writes each tick into its link's own signal. The maps and the order are not
    /// touched, so no list re-renders: only what reads those links updates.
    pub fn apply_progress(&self, ticks: &[ProgressTick]) {
        self.links.with_untracked(|map| {
            for tick in ticks {
                if let Some(signal) = map.get(&tick.id) {
                    signal.update(|link| {
                        link.bytes_loaded = tick.bytes_loaded;
                        link.speed_bps = tick.speed_bps;
                        link.eta_secs = tick.eta_secs;
                        link.connections = tick.connections;
                    });
                }
            }
        });
    }

    /// Links in `list`. Tracks the list's packages but not their links' signals, so it
    /// does not re-run on progress.
    pub fn link_count(&self, list: ListKind) -> usize {
        let order = self.order(list);
        let packages = self.packages;
        order.with(|ids| {
            packages.with(|map| {
                ids.iter()
                    .filter_map(|id| map.get(id))
                    .map(|signal| signal.with(|p| p.links.len()))
                    .sum()
            })
        })
    }
}

impl Lists {
    fn bump_search_revision(&self) {
        self.search_revision.update(|r| *r = r.wrapping_add(1));
    }
}

/// Whether two versions of a link read the same to the search.
fn same_search_text(a: &LinkInfo, b: &LinkInfo) -> bool {
    a.name == b.name && a.host == b.host && a.url == b.url && a.comment == b.comment
}

fn set_if_changed<T: PartialEq + Send + Sync + 'static>(signal: RwSignal<T>, value: T) {
    if signal.with_untracked(|current| *current != value) {
        signal.set(value);
    }
}

/// Frees the signals of removed items once the views that read them have been taken
/// down (that happens in this turn of the event loop; disposal waits for the next).
fn dispose_later<T: Send + Sync + 'static>(signals: Vec<RwSignal<T>>) {
    if signals.is_empty() {
        return;
    }
    set_timeout(
        move || {
            for signal in signals {
                signal.dispose();
            }
        },
        Duration::ZERO,
    );
}
