//! Moving checked links from the Grabber to the Downloads list: by the user's confirm,
//! or for each link as soon as its check allows it when auto add is on.

use std::collections::HashSet;

use ferrofetch_shared::{ExtractState, LinkId, LinkState, ListKind, PackageId, PackageInfo, Selection};

use super::actor::{unix_now, Actor};
use super::grabber::movable;
use super::grouper::{insert_in_order, Grouper};

impl Actor {
    /// Moves the selected Grabber links (a selected package: all its links; nothing
    /// selected: the whole Grabber) that can be downloaded to Downloads. Offline, web
    /// page, unsupported and still checking links stay where they are.
    pub(super) fn confirm(&mut self, sel: Selection) {
        let everything = sel.packages.is_empty() && sel.links.is_empty();
        let links: Vec<LinkId> = if everything {
            self.model.links_in(ListKind::Grabber).map(|l| l.id).collect()
        } else {
            self.model.expand(&sel)
        };
        self.move_to_downloads(links);
        self.schedule();
    }

    /// Package by package, in Grabber order: the movable ones of `links` join the
    /// Downloads package of the same name and folder, or their whole package moves when
    /// all of it goes, or a copy of it is made for them. What stays keeps its package.
    pub(super) fn move_to_downloads(&mut self, links: Vec<LinkId>) {
        let moving: HashSet<LinkId> = links
            .into_iter()
            .filter(|id| {
                self.model.link(*id).is_some_and(|l| {
                    movable(l) && self.model.package(l.package_id).is_some_and(|p| p.list == ListKind::Grabber)
                })
            })
            .collect();
        if moving.is_empty() {
            return;
        }
        let mut downloads = Grouper::new(&self.model, ListKind::Downloads);
        let order: Vec<PackageId> = self.model.list(ListKind::Grabber).to_vec();
        for from in order {
            let Some(p) = self.model.package(from) else { continue };
            let going: Vec<LinkId> = p.links.iter().copied().filter(|l| moving.contains(l)).collect();
            if going.is_empty() {
                continue;
            }
            let whole = going.len() == p.links.len();
            match downloads.find(&p.name, &p.save_to) {
                Some(target) => self.join_downloads(going, from, target, &mut downloads),
                None if whole => self.move_package_to_downloads(from, &mut downloads),
                None => {
                    let target = self.copy_to_downloads(from, &mut downloads);
                    self.join_downloads(going, from, target, &mut downloads);
                }
            }
        }
        self.touch_list(ListKind::Grabber);
        self.touch_list(ListKind::Downloads);
    }

    fn move_package_to_downloads(&mut self, id: PackageId, downloads: &mut Grouper) {
        self.model.list_mut(ListKind::Grabber).retain(|p| *p != id);
        self.model.list_mut(ListKind::Downloads).push(id);
        if let Some(p) = self.model.package_mut(id) {
            p.list = ListKind::Downloads;
        }
        if let Some(p) = self.model.package(id) {
            downloads.add_package(p);
        }
        self.touch_package(id);
        // Never judged while in the Grabber; it may already be complete.
        self.affect(id);
    }

    /// A new, empty Downloads package with the settings of Grabber package `from`.
    fn copy_to_downloads(&mut self, from: PackageId, downloads: &mut Grouper) -> PackageId {
        let id = self.model.new_package_id();
        let Some(source) = self.model.package(from) else { return id };
        let package = PackageInfo {
            id,
            list: ListKind::Downloads,
            links: Vec::new(),
            extract_state: ExtractState::Idle,
            added_at: unix_now(),
            finish_announced: false,
            ..source.clone()
        };
        downloads.add_package(&package);
        let end = self.model.list(ListKind::Downloads).len();
        self.model.insert_package(package, end);
        self.touch_package(id);
        id
    }

    /// Moves `links` of Grabber package `from` into Downloads package `target`, after
    /// its links and under names unique there; `from` goes once empty.
    fn join_downloads(&mut self, links: Vec<LinkId>, from: PackageId, target: PackageId, downloads: &mut Grouper) {
        let mut finished_arrived = false;
        let gone: HashSet<LinkId> = links.iter().copied().collect();
        for id in links {
            let Some(name) = self.model.link(id).map(|l| l.name.clone()) else { continue };
            let name = downloads.take_name(&self.model, target, &name);
            if let Some(link) = self.model.link_mut(id) {
                link.package_id = target;
                link.name = name;
                finished_arrived |= link.enabled && link.state == LinkState::Finished;
            }
            if let Some(p) = self.model.package_mut(target) {
                insert_in_order(&mut p.links, id);
            }
            self.touch_link(id);
        }
        // One pass, not one per link: a confirm can move thousands.
        if let Some(p) = self.model.package_mut(from) {
            p.links.retain(|l| !gone.contains(l));
        }
        if finished_arrived {
            self.unannounce(target);
        }
        if self.model.package(from).is_some_and(|p| p.links.is_empty()) {
            self.drop_package(from);
        } else {
            self.touch_package(from);
        }
        self.touch_package(target);
        self.affect(target);
    }
}
