//! The Link Grabber's quick-filter counts, kept from the engine's events link by link
//! (`FilterCounts` in `filters.rs`), so a check result costs the work for its own link.
//!
//! One rule says which links count: **a link is in the Grabber while it exists and a
//! Grabber package lists it.** The same rule as walking the Grabber's packages and their
//! links (what the table and its actions do), so the counts and what the table shows
//! never disagree for longer than one event; a snapshot counts everything again.

use std::collections::HashMap;

use super::filters::{FilterCounts, LinkFacts};
use crate::{LinkId, LinkInfo, ListKind, PackageId, PackageInfo};

#[derive(Clone, Debug, Default)]
pub struct GrabberIndex {
    /// Each package's list and links, as the events last said.
    packages: HashMap<PackageId, (ListKind, Vec<LinkId>)>,
    /// Each link's facts, as the events last said.
    links: HashMap<LinkId, LinkFacts>,
    /// How many Grabber packages list each link (normally one).
    listed: HashMap<LinkId, usize>,
    /// The facts each link is counted with now.
    counted: HashMap<LinkId, LinkFacts>,
    counts: FilterCounts,
}

impl GrabberIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// The counts over the Grabber's links now.
    pub fn counts(&self) -> &FilterCounts {
        &self.counts
    }

    /// Everything anew (a snapshot).
    pub fn snapshot(&mut self, packages: &[PackageInfo], links: &[LinkInfo]) {
        *self = Self::new();
        for p in packages {
            self.set_package(p);
        }
        for l in links {
            self.links.insert(l.id, LinkFacts::of(l));
        }
        let all: Vec<LinkId> = self.links.keys().copied().collect();
        self.recount(all);
    }

    /// `PackagesUpserted`. True when the counts changed.
    pub fn packages_upserted(&mut self, packages: &[PackageInfo]) -> bool {
        let mut affected = Vec::new();
        for p in packages {
            if let Some((_, old)) = self.packages.get(&p.id) {
                affected.extend(old.iter().copied());
            }
            affected.extend(p.links.iter().copied());
            self.set_package(p);
        }
        self.recount(affected)
    }

    /// `LinksUpserted`. True when the counts changed.
    pub fn links_upserted(&mut self, links: &[LinkInfo]) -> bool {
        for l in links {
            self.links.insert(l.id, LinkFacts::of(l));
        }
        self.recount(links.iter().map(|l| l.id).collect())
    }

    /// `Removed`. True when the counts changed.
    pub fn removed(&mut self, packages: &[PackageId], links: &[LinkId]) -> bool {
        let mut affected: Vec<LinkId> = links.to_vec();
        for id in packages {
            if let Some((list, old)) = self.packages.remove(id) {
                if list == ListKind::Grabber {
                    self.unlist(&old);
                }
                affected.extend(old);
            }
        }
        for id in links {
            self.links.remove(id);
        }
        self.recount(affected)
    }

    /// Records package `p`, keeping `listed` in step with its old and new links.
    fn set_package(&mut self, p: &PackageInfo) {
        if let Some((list, old)) = self.packages.remove(&p.id) {
            if list == ListKind::Grabber {
                self.unlist(&old);
            }
        }
        if p.list == ListKind::Grabber {
            for id in &p.links {
                *self.listed.entry(*id).or_default() += 1;
            }
        }
        self.packages.insert(p.id, (p.list, p.links.clone()));
    }

    fn unlist(&mut self, links: &[LinkId]) {
        for id in links {
            if let Some(n) = self.listed.get_mut(id) {
                *n -= 1;
                if *n == 0 {
                    self.listed.remove(id);
                }
            }
        }
    }

    /// The one rule: a link counts while it exists and a Grabber package lists it.
    fn in_grabber(&self, id: LinkId) -> Option<&LinkFacts> {
        self.listed
            .contains_key(&id)
            .then(|| self.links.get(&id))
            .flatten()
    }

    /// Brings `ids` up to date in the counts. True when anything changed.
    fn recount(&mut self, ids: Vec<LinkId>) -> bool {
        let mut changed = false;
        for id in ids {
            let now = self.in_grabber(id).cloned();
            let before = self.counted.get(&id);
            if before == now.as_ref() {
                continue;
            }
            if let Some(f) = self.counted.remove(&id) {
                self.counts.remove(&f);
            }
            if let Some(f) = now {
                self.counts.add(&f);
                self.counted.insert(id, f);
            }
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::filters::{file_type, AvailabilityEntry, FileType};
    use crate::view::rows::tests::{link, package};
    use crate::{Availability, LinkState};

    /// The lists as a client that applies every event would hold them, and the index
    /// fed the same events.
    struct World {
        packages: HashMap<PackageId, PackageInfo>,
        links: HashMap<LinkId, LinkInfo>,
        index: GrabberIndex,
    }

    impl World {
        fn new(packages: Vec<PackageInfo>, links: Vec<LinkInfo>) -> Self {
            let mut index = GrabberIndex::new();
            index.snapshot(&packages, &links);
            Self {
                packages: packages.into_iter().map(|p| (p.id, p)).collect(),
                links: links.into_iter().map(|l| (l.id, l)).collect(),
                index,
            }
        }

        fn packages(&mut self, packages: Vec<PackageInfo>) {
            self.index.packages_upserted(&packages);
            for p in packages {
                self.packages.insert(p.id, p);
            }
        }

        fn links(&mut self, links: Vec<LinkInfo>) {
            self.index.links_upserted(&links);
            for l in links {
                self.links.insert(l.id, l);
            }
        }

        fn removed(&mut self, packages: &[PackageId], links: &[LinkId]) {
            self.index.removed(packages, links);
            for p in packages {
                self.packages.remove(p);
            }
            for l in links {
                self.links.remove(l);
            }
        }

        fn snapshot(&mut self) {
            let packages: Vec<PackageInfo> = self.packages.values().cloned().collect();
            let links: Vec<LinkInfo> = self.links.values().cloned().collect();
            self.index.snapshot(&packages, &links);
        }

        /// Counted independently, straight from the lists: every link a Grabber
        /// package lists, once, keyed by what the filters see of it, written out here
        /// (host, file type, and its availability, `None` while it is being checked).
        fn full_count(&self) -> HashMap<Key, usize> {
            let mut out = HashMap::new();
            let mut seen = std::collections::HashSet::new();
            for p in self
                .packages
                .values()
                .filter(|p| p.list == ListKind::Grabber)
            {
                for id in &p.links {
                    let Some(l) = self.links.get(id) else {
                        continue;
                    };
                    if !seen.insert(*id) {
                        continue;
                    }
                    let availability = (l.state != LinkState::Checking).then_some(l.availability);
                    let key = (l.host.clone(), file_type(&l.name), availability);
                    *out.entry(key).or_default() += 1;
                }
            }
            out
        }

        /// The index's counts in the same shape.
        fn counted(&self) -> HashMap<Key, usize> {
            self.index
                .counts()
                .combinations()
                .map(|(facts, n)| {
                    let availability = match facts.entry {
                        AvailabilityEntry::Checking => None,
                        AvailabilityEntry::Is(a) => Some(a),
                    };
                    ((facts.host.clone(), facts.kind, availability), n)
                })
                .collect()
        }

        fn check(&self, step: &str) {
            assert_eq!(self.counted(), self.full_count(), "{step}");
        }
    }

    type Key = (String, FileType, Option<Availability>);

    fn grabber(id: u64, links: &[u64]) -> PackageInfo {
        let mut p = package(id, links);
        p.list = ListKind::Grabber;
        p
    }

    fn downloads(id: u64, links: &[u64]) -> PackageInfo {
        package(id, links)
    }

    /// Grabber package 1 with links 11 and 12, Grabber package 2 with link 21,
    /// Downloads package 3 with link 31.
    fn start() -> World {
        let mut l11 = link(11, 1);
        l11.state = LinkState::Checking;
        l11.availability = Availability::Unknown;
        let mut l12 = link(12, 1);
        l12.availability = Availability::Offline;
        World::new(
            vec![
                grabber(1, &[11, 12]),
                grabber(2, &[21]),
                downloads(3, &[31]),
            ],
            vec![l11, l12, link(21, 2), link(31, 3)],
        )
    }

    #[test]
    fn snapshot_counts_the_grabber_only() {
        let w = start();
        w.check("snapshot");
        assert_eq!(w.index.counts().total(), 3);
    }

    #[test]
    fn a_confirm_in_either_event_order() {
        // Package event first: Downloads package 3 lists 21, package 2 is emptied
        // and removed; then the link names its new package.
        let mut w = start();
        w.packages(vec![grabber(2, &[]), downloads(3, &[31, 21])]);
        w.check("package event first");
        assert_eq!(w.index.counts().total(), 2);
        let mut moved = link(21, 3);
        moved.name = "file21 (2).bin".into();
        w.links(vec![moved]);
        w.removed(&[PackageId(2)], &[]);
        w.check("then the link event");
        assert_eq!(w.index.counts().total(), 2);

        // Link event first: the link names Downloads package 3 while package 1 still
        // lists it; it stays counted until the package event says otherwise.
        let mut w = start();
        w.links(vec![link(12, 3)]);
        w.check("link event first");
        w.packages(vec![grabber(1, &[11]), downloads(3, &[31, 12])]);
        w.check("then the package event");
        assert_eq!(w.index.counts().total(), 2);

        // A whole package moves: its list changes.
        let mut w = start();
        let mut moved = grabber(1, &[11, 12]);
        moved.list = ListKind::Downloads;
        w.packages(vec![moved]);
        w.check("package moved");
        assert_eq!(w.index.counts().total(), 1);
    }

    #[test]
    fn a_check_result_changes_host_name_and_availability() {
        let mut w = start();
        let mut l11 = link(11, 1);
        l11.host = "mirror.example".into();
        l11.name = "movie.mkv".into();
        l11.availability = Availability::Online;
        l11.state = LinkState::Queued;
        w.links(vec![l11]);
        w.check("checked");
        assert_eq!(w.index.counts().movable_shown(&Default::default()), 2);
    }

    #[test]
    fn removals_and_moves_inside_the_grabber() {
        // A package removed with its links.
        let mut w = start();
        w.removed(&[PackageId(1)], &[LinkId(11), LinkId(12)]);
        w.check("package removed");
        assert_eq!(w.index.counts().total(), 1);

        // A link moved from one Grabber package to another: still counted once.
        let mut w = start();
        w.packages(vec![grabber(1, &[11]), grabber(2, &[21, 12])]);
        w.links(vec![{
            let mut l = link(12, 2);
            l.availability = Availability::Offline;
            l
        }]);
        w.check("moved between packages");
        assert_eq!(w.index.counts().total(), 3);

        // A link that leaves while its package stays.
        w.removed(&[], &[LinkId(21)]);
        w.packages(vec![grabber(2, &[12])]);
        w.check("one link removed");
        assert_eq!(w.index.counts().total(), 2);
    }

    #[test]
    fn events_applied_twice_and_a_snapshot_in_between() {
        let mut w = start();
        let mut added = link(13, 1);
        added.host = "new.example".into();
        for _ in 0..2 {
            w.packages(vec![grabber(1, &[11, 12, 13])]);
            w.links(vec![added.clone()]);
        }
        w.check("twice");
        assert_eq!(w.index.counts().total(), 4);
        w.snapshot();
        w.check("snapshot in between");
        w.removed(&[], &[LinkId(13)]);
        w.removed(&[], &[LinkId(13)]);
        w.packages(vec![grabber(1, &[11, 12])]);
        w.check("removed twice");
        assert_eq!(w.index.counts().total(), 3);
        // Unknown ids change nothing.
        assert!(!w.index.removed(&[PackageId(99)], &[LinkId(99)]));
    }
}
