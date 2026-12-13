//! Collects what one engine step changed and turns it into as few events as possible,
//! sent after the step, so subscribers never see a half-applied change.

use std::collections::HashSet;

use ferrofetch_shared::{EngineEvent, LinkId, ListKind, PackageId};

use crate::queue::Model;

/// Pending list changes, in the order they were first touched.
#[derive(Default)]
pub(crate) struct Feed {
    packages: Vec<PackageId>,
    links: Vec<LinkId>,
    removed_packages: Vec<PackageId>,
    removed_links: Vec<LinkId>,
    reordered: Vec<ListKind>,
    seen_packages: HashSet<PackageId>,
    seen_links: HashSet<LinkId>,
}

impl Feed {
    pub fn package(&mut self, id: PackageId) {
        if self.seen_packages.insert(id) {
            self.packages.push(id);
        }
    }

    pub fn link(&mut self, id: LinkId) {
        if self.seen_links.insert(id) {
            self.links.push(id);
        }
    }

    pub fn removed_package(&mut self, id: PackageId) {
        self.removed_packages.push(id);
    }

    pub fn removed_link(&mut self, id: LinkId) {
        self.removed_links.push(id);
    }

    pub fn reordered(&mut self, list: ListKind) {
        if !self.reordered.contains(&list) {
            self.reordered.push(list);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
            && self.links.is_empty()
            && self.removed_packages.is_empty()
            && self.removed_links.is_empty()
            && self.reordered.is_empty()
    }

    /// The events for everything pending, read from the model as it is now, and a clean
    /// slate. Removals come first, then packages before their links (a link's package
    /// must be known when the link arrives), then new list orders.
    pub fn take(&mut self, model: &Model) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        let removed_links: Vec<LinkId> = std::mem::take(&mut self.removed_links)
            .into_iter()
            .filter(|id| model.link(*id).is_none())
            .collect();
        let removed_packages: Vec<PackageId> = std::mem::take(&mut self.removed_packages)
            .into_iter()
            .filter(|id| model.package(*id).is_none())
            .collect();
        if !removed_links.is_empty() || !removed_packages.is_empty() {
            events.push(EngineEvent::Removed { packages: removed_packages, links: removed_links });
        }
        let packages: Vec<_> = std::mem::take(&mut self.packages)
            .into_iter()
            .filter_map(|id| model.package(id).cloned())
            .collect();
        if !packages.is_empty() {
            events.push(EngineEvent::PackagesUpserted(packages));
        }
        let links: Vec<_> = std::mem::take(&mut self.links)
            .into_iter()
            .filter_map(|id| model.link(id).cloned())
            .collect();
        if !links.is_empty() {
            events.push(EngineEvent::LinksUpserted(links));
        }
        for list in std::mem::take(&mut self.reordered) {
            events.push(EngineEvent::Reordered { list, packages: model.list(list).to_vec() });
        }
        self.seen_packages.clear();
        self.seen_links.clear();
        events
    }
}
