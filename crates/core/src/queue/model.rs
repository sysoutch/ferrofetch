//! The two lists in memory: packages in order per list, links in order per package.
//! Owned by the engine task alone, so it needs no locking.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ferrofetch_shared::{LinkId, LinkInfo, LinkState, ListKind, PackageId, PackageInfo, Selection};

pub(crate) struct Model {
    grabber: Vec<PackageId>,
    downloads: Vec<PackageId>,
    packages: HashMap<PackageId, PackageInfo>,
    links: HashMap<LinkId, LinkInfo>,
    next_package: u64,
    next_link: u64,
}

impl Model {
    /// Builds the lists from what storage loaded. `packages` arrive in list order and each
    /// package's `links` in link order; a listed link that did not load is dropped from it.
    pub fn new(packages: Vec<PackageInfo>, links: Vec<LinkInfo>, next_ids: (u64, u64)) -> Model {
        let mut model = Model {
            grabber: Vec::new(),
            downloads: Vec::new(),
            packages: HashMap::new(),
            links: links.into_iter().map(|l| (l.id, l)).collect(),
            next_package: next_ids.0,
            next_link: next_ids.1,
        };
        for mut p in packages {
            p.links.retain(|id| model.links.contains_key(id));
            model.list_mut(p.list).push(p.id);
            model.packages.insert(p.id, p);
        }
        // A link whose package did not load cannot be shown anywhere.
        let packages = &model.packages;
        model.links.retain(|_, l| packages.contains_key(&l.package_id));
        model
    }

    pub fn list(&self, list: ListKind) -> &[PackageId] {
        match list {
            ListKind::Grabber => &self.grabber,
            ListKind::Downloads => &self.downloads,
        }
    }

    pub fn list_mut(&mut self, list: ListKind) -> &mut Vec<PackageId> {
        match list {
            ListKind::Grabber => &mut self.grabber,
            ListKind::Downloads => &mut self.downloads,
        }
    }

    pub fn package(&self, id: PackageId) -> Option<&PackageInfo> {
        self.packages.get(&id)
    }

    pub fn package_mut(&mut self, id: PackageId) -> Option<&mut PackageInfo> {
        self.packages.get_mut(&id)
    }

    pub fn link(&self, id: LinkId) -> Option<&LinkInfo> {
        self.links.get(&id)
    }

    pub fn link_mut(&mut self, id: LinkId) -> Option<&mut LinkInfo> {
        self.links.get_mut(&id)
    }

    /// Index of the package inside its own list.
    pub fn position(&self, id: PackageId) -> Option<usize> {
        let list = self.packages.get(&id)?.list;
        self.list(list).iter().position(|p| *p == id)
    }

    pub fn new_package_id(&mut self) -> PackageId {
        let id = PackageId(self.next_package);
        self.next_package += 1;
        id
    }

    pub fn new_link_id(&mut self) -> LinkId {
        let id = LinkId(self.next_link);
        self.next_link += 1;
        id
    }

    /// Puts `p` into its list at `index` (clamped). Its `links` must already be inserted.
    pub fn insert_package(&mut self, p: PackageInfo, index: usize) {
        let list = self.list_mut(p.list);
        list.insert(index.min(list.len()), p.id);
        self.packages.insert(p.id, p);
    }

    pub fn insert_link(&mut self, l: LinkInfo) {
        self.links.insert(l.id, l);
    }

    /// Takes the link out of the model and out of its package's order.
    pub fn remove_link(&mut self, id: LinkId) -> Option<LinkInfo> {
        let link = self.links.remove(&id)?;
        if let Some(p) = self.packages.get_mut(&link.package_id) {
            p.links.retain(|l| *l != id);
        }
        Some(link)
    }

    /// Takes the link out of the model only; the caller takes it out of its package's
    /// order (in one pass for many links, where `remove_link` would scan per link).
    pub fn take_link(&mut self, id: LinkId) -> Option<LinkInfo> {
        self.links.remove(&id)
    }

    /// Takes the package and all its links out.
    pub fn remove_package(&mut self, id: PackageId) -> Option<(PackageInfo, Vec<LinkInfo>)> {
        let p = self.packages.remove(&id)?;
        self.list_mut(p.list).retain(|x| *x != id);
        let links = p.links.iter().filter_map(|l| self.links.remove(l)).collect();
        Some((p, links))
    }

    /// Every package id, Grabber first, each list in order.
    pub fn all_packages(&self) -> impl Iterator<Item = PackageId> + '_ {
        self.grabber.iter().chain(self.downloads.iter()).copied()
    }

    /// Links of one list in display order: package by package.
    pub fn links_in(&self, list: ListKind) -> impl Iterator<Item = &LinkInfo> + '_ {
        self.list(list)
            .iter()
            .filter_map(|p| self.packages.get(p))
            .flat_map(|p| p.links.iter().filter_map(|l| self.links.get(l)))
    }

    pub fn links_of(&self, package: PackageId) -> impl Iterator<Item = &LinkInfo> + '_ {
        self.packages
            .get(&package)
            .into_iter()
            .flat_map(|p| p.links.iter().filter_map(|l| self.links.get(l)))
    }

    /// Selected links plus every link of the selected packages, without duplicates, in
    /// display order. Unknown ids are ignored.
    pub fn expand(&self, sel: &Selection) -> Vec<LinkId> {
        let packages: HashSet<PackageId> = sel.packages.iter().copied().collect();
        let links: HashSet<LinkId> = sel.links.iter().copied().collect();
        let mut out = Vec::new();
        for p in self.all_packages().filter_map(|p| self.packages.get(&p)) {
            let whole = packages.contains(&p.id);
            out.extend(p.links.iter().copied().filter(|l| whole || links.contains(l)));
        }
        out
    }

    /// Selected packages in display order, unknown ids ignored.
    pub fn selected_packages(&self, ids: &[PackageId]) -> Vec<PackageId> {
        let wanted: HashSet<PackageId> = ids.iter().copied().collect();
        self.all_packages().filter(|p| wanted.contains(p)).collect()
    }

    /// Selected links in display order, unknown ids ignored.
    pub fn selected_links(&self, ids: &[LinkId]) -> Vec<LinkId> {
        self.expand(&Selection { packages: vec![], links: ids.to_vec() })
    }

    /// Where the link's file goes: the package folder joined with the link name.
    pub fn target_of(&self, id: LinkId) -> Option<PathBuf> {
        let link = self.links.get(&id)?;
        let package = self.packages.get(&link.package_id)?;
        Some(Path::new(&package.save_to).join(&link.name))
    }

    /// Whether the file at the link's target is the link's own download: the link is
    /// `Finished`, or it carries a `finished_at`. A link keeps that time when its
    /// finished file fails a checksum afterwards (the checked file stays under its final
    /// name) and through the retry that follows, until the file is replaced by a new
    /// download or deleted by a reset. Saved with the link, so it holds across a
    /// restart. Any other file at the target is the user's or another link's.
    pub fn owns_finished_file(&self, id: LinkId) -> bool {
        self.links.get(&id).is_some_and(|l| l.state == LinkState::Finished || l.finished_at.is_some())
    }

    /// The files other links may have a partial download at: the target of every link
    /// but `except` that is running (`running`) or holds progress without being
    /// finished. Cheap for big lists: a path is only built for those few links.
    pub fn partial_targets(&self, except: &HashSet<LinkId>, running: impl Fn(LinkId) -> bool) -> HashSet<PathBuf> {
        self.links
            .values()
            .filter(|l| !except.contains(&l.id))
            .filter(|l| running(l.id) || (l.bytes_loaded > 0 && l.state != LinkState::Finished))
            .filter_map(|l| self.target_of(l.id))
            .collect()
    }

    /// Both lists in display order, Grabber first, as the snapshot carries them.
    pub fn snapshot(&self) -> (Vec<PackageInfo>, Vec<LinkInfo>) {
        let packages: Vec<PackageInfo> =
            self.all_packages().filter_map(|p| self.packages.get(&p).cloned()).collect();
        let links = packages
            .iter()
            .flat_map(|p| p.links.iter().filter_map(|l| self.links.get(l).cloned()))
            .collect();
        (packages, links)
    }
}
