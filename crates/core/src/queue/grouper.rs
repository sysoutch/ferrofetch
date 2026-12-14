//! Finding a list's package by name and folder, and the link names already taken in a
//! package, without scanning the whole list for every link: built once per change and
//! kept up to date while it runs, so placing a paste of thousands of links stays linear.

use std::collections::{HashMap, HashSet};

use ferrofetch_shared::{LinkId, ListKind, PackageId, PackageInfo};

use super::Model;
use crate::packaging::unique_name;

pub(super) struct Grouper {
    /// (name in lower case, folder) of each package of the list; the first package wins
    /// when two share both, as in the list's order.
    by_key: HashMap<(String, String), PackageId>,
    /// Link names (lower case: Windows sees `A.zip` and `a.zip` as one file) per package,
    /// filled the first time a package is asked about.
    names: HashMap<PackageId, HashSet<String>>,
}

impl Grouper {
    pub fn new(model: &Model, list: ListKind) -> Grouper {
        let mut by_key = HashMap::new();
        for p in model.list(list).iter().filter_map(|id| model.package(*id)) {
            by_key.entry(key(&p.name, &p.save_to)).or_insert(p.id);
        }
        Grouper { by_key, names: HashMap::new() }
    }

    /// The package of this list with this name (any letter case) and folder.
    pub fn find(&self, name: &str, save_to: &str) -> Option<PackageId> {
        self.by_key.get(&key(name, save_to)).copied()
    }

    /// A package that joined the list.
    pub fn add_package(&mut self, p: &PackageInfo) {
        self.by_key.entry(key(&p.name, &p.save_to)).or_insert(p.id);
    }

    /// A package that left the list or was removed.
    pub fn forget_package(&mut self, id: PackageId) {
        self.by_key.retain(|_, p| *p != id);
        self.names.remove(&id);
    }

    /// `wanted`, or the first free `name (2).ext` ... among the other links of `package`;
    /// the name is taken from then on. Call before the link is in the package.
    pub fn take_name(&mut self, model: &Model, package: PackageId, wanted: &str) -> String {
        let taken = self.names_of(model, package);
        let name = unique_name(wanted, |n| taken.contains(&n.to_lowercase()));
        taken.insert(name.to_lowercase());
        name
    }

    /// The link named `name` leaves `package` (or is renamed): its name is free again.
    pub fn release_name(&mut self, model: &Model, package: PackageId, name: &str) {
        self.names_of(model, package).remove(&name.to_lowercase());
    }

    fn names_of(&mut self, model: &Model, package: PackageId) -> &mut HashSet<String> {
        self.names
            .entry(package)
            .or_insert_with(|| model.links_of(package).map(|l| l.name.to_lowercase()).collect())
    }
}

fn key(name: &str, save_to: &str) -> (String, String) {
    (name.to_lowercase(), save_to.to_string())
}

/// Puts `id` at the end of `links`, but before any links at the end that were added
/// after it (higher ids). Links of one paste are checked in parallel and arrive in any
/// order; this keeps them in the order they were pasted without touching the order the
/// user gave the links already there.
pub(super) fn insert_in_order(links: &mut Vec<LinkId>, id: LinkId) {
    let mut at = links.len();
    while at > 0 && links[at - 1] > id {
        at -= 1;
    }
    links.insert(at, id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_arrivals_keep_paste_order_at_the_end() {
        let ids = |v: &[u64]| v.iter().map(|i| LinkId(*i)).collect::<Vec<_>>();
        // The user moved 9 before 2; 5 and 7 arrived before 6.
        let mut links = ids(&[9, 2, 5, 7]);
        insert_in_order(&mut links, LinkId(6));
        assert_eq!(links, ids(&[9, 2, 5, 6, 7]));
        insert_in_order(&mut links, LinkId(10));
        assert_eq!(links, ids(&[9, 2, 5, 6, 7, 10]));
    }
}
