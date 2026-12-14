//! What changed since the last save, turned into one `ChangeSet` when it is time to write.

use std::collections::HashSet;

use ferrofetch_shared::{LinkId, ListKind, PackageId};

use super::persist::Unsaved;
use super::Model;
use crate::storage::ChangeSet;

#[derive(Default)]
pub(crate) struct Dirty {
    packages: HashSet<PackageId>,
    links: HashSet<LinkId>,
    /// Lists whose order changed: every package in them gets its new position stored.
    lists: HashSet<ListKind>,
    removed_packages: HashSet<PackageId>,
    removed_links: HashSet<LinkId>,
    /// Something other than byte counts changed and should be written now.
    pub urgent: bool,
}

impl Dirty {
    pub fn package(&mut self, id: PackageId) {
        self.packages.insert(id);
        self.urgent = true;
    }

    pub fn link(&mut self, id: LinkId) {
        self.links.insert(id);
        self.urgent = true;
    }

    /// Only the byte count moved; written with the next periodic flush.
    pub fn progress(&mut self, id: LinkId) {
        self.links.insert(id);
    }

    pub fn list(&mut self, list: ListKind) {
        self.lists.insert(list);
        self.urgent = true;
    }

    pub fn removed_package(&mut self, id: PackageId) {
        self.removed_packages.insert(id);
        self.urgent = true;
    }

    pub fn removed_link(&mut self, id: LinkId) {
        self.removed_links.insert(id);
        self.urgent = true;
    }

    /// What a failed save named is pending again. Not urgent: it is tried with the next
    /// periodic flush (or with the next change), not at once in a tight loop. Complete
    /// because a failed save writes nothing at all (one transaction), so exactly the
    /// rows it named are behind the model, and `take` reads each of them, or its
    /// absence, from the model as it is when the retry is made.
    pub fn put_back(&mut self, unsaved: Unsaved) {
        self.packages.extend(unsaved.packages);
        self.links.extend(unsaved.links);
        self.removed_packages.extend(unsaved.removed_packages);
        self.removed_links.extend(unsaved.removed_links);
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
            && self.links.is_empty()
            && self.lists.is_empty()
            && self.removed_packages.is_empty()
            && self.removed_links.is_empty()
    }

    /// The change set for everything pending, read from the model as it is now.
    /// Whatever no longer exists in the model is only removed, never upserted.
    pub fn take(&mut self, model: &Model) -> ChangeSet {
        let mut changes = ChangeSet::default();
        let mut packages: Vec<PackageId> = std::mem::take(&mut self.packages).into_iter().collect();
        for list in std::mem::take(&mut self.lists) {
            packages.extend(model.list(list).iter().copied());
        }
        packages.sort();
        packages.dedup();
        for id in packages {
            if let (Some(p), Some(position)) = (model.package(id), model.position(id)) {
                changes.upsert_packages.push((p.clone(), position as i64));
            }
        }
        let mut links: Vec<LinkId> = std::mem::take(&mut self.links).into_iter().collect();
        links.sort();
        changes.upsert_links = links.into_iter().filter_map(|id| model.link(id).cloned()).collect();
        changes.remove_packages = std::mem::take(&mut self.removed_packages)
            .into_iter()
            .filter(|id| model.package(*id).is_none())
            .collect();
        changes.remove_links = std::mem::take(&mut self.removed_links)
            .into_iter()
            .filter(|id| model.link(*id).is_none())
            .collect();
        self.urgent = false;
        changes
    }
}
