//! Editing the lists: adding, confirming, priorities, moving, sorting, merging, splitting
//! and patching packages and links. Run-state actions live in `control.rs`.

use std::collections::HashSet;
use std::path::PathBuf;

use ferrofetch_shared::{
    AddLinksRequest, Availability, ExtractState, LinkId, LinkInfo, LinkPatch, LinkState, ListKind,
    MoveTarget, PackageId, PackageInfo, PackagePatch, Priority, Selection,
};
use url::Url;

use super::actor::{unix_now, Actor};
use super::relocate::{Edit, Relocation};
use super::Reply;
use super::sort::{self, Column, Key};
use crate::constants::DEFAULT_PACKAGE_NAME;
use crate::error::EngineError;
use crate::transfer::{file_name_from_response, sanitize_file_name};

impl Actor {
    /// Temporary intake until the link grabber exists (Task 9 replaces this function):
    /// every http or https URL in `req.text`, one per line, goes straight to the end of
    /// the Downloads list as one package.
    pub(super) fn add_links_direct(&mut self, req: AddLinksRequest) -> Result<(), EngineError> {
        let urls: Vec<Url> = req
            .text
            .lines()
            .filter_map(|line| Url::parse(line.trim()).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .collect();
        if urls.is_empty() {
            return Err(EngineError("No http or https links found.".into()));
        }
        let package_id = self.model.new_package_id();
        let now = unix_now();
        let mut ids = Vec::new();
        for url in urls {
            let id = self.model.new_link_id();
            ids.push(id);
            self.model.insert_link(new_link(id, package_id, &url, now));
            self.touch_link(id);
        }
        let settings = &self.settings;
        let package = PackageInfo {
            id: package_id,
            list: ListKind::Downloads,
            name: req
                .package_name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_PACKAGE_NAME.to_string()),
            save_to: req
                .save_to
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| settings.general.download_dir.clone()),
            comment: String::new(),
            priority: req.priority,
            archive_password: req.archive_password,
            auto_extract: req.auto_extract.unwrap_or(settings.extraction.enabled),
            extract_state: ExtractState::Idle,
            links: ids,
            added_at: now,
            finish_announced: false,
        };
        let end = self.model.list(ListKind::Downloads).len();
        self.model.insert_package(package, end);
        self.touch_package(package_id);
        self.touch_list(ListKind::Downloads);
        if req.auto_start {
            self.start();
        } else {
            self.schedule();
        }
        Ok(())
    }

    /// Moves the selected Grabber packages (or every one, for an empty selection) to the
    /// end of the Downloads list, keeping their order. A selected link takes its package.
    pub(super) fn confirm(&mut self, sel: Selection) {
        let everything = sel.packages.is_empty() && sel.links.is_empty();
        let chosen: HashSet<PackageId> = if everything {
            self.model.list(ListKind::Grabber).iter().copied().collect()
        } else {
            let of_links = self.model.selected_links(&sel.links);
            let of_links = of_links.iter().filter_map(|l| self.model.link(*l)).map(|l| l.package_id);
            sel.packages.iter().copied().chain(of_links).collect()
        };
        let moving: Vec<PackageId> =
            self.model.list(ListKind::Grabber).iter().copied().filter(|p| chosen.contains(p)).collect();
        if moving.is_empty() {
            return;
        }
        self.model.list_mut(ListKind::Grabber).retain(|p| !chosen.contains(p));
        for id in moving {
            if let Some(p) = self.model.package_mut(id) {
                p.list = ListKind::Downloads;
            }
            self.model.list_mut(ListKind::Downloads).push(id);
            self.touch_package(id);
            // Never judged while in the Grabber; it may already be complete.
            self.affect(id);
        }
        self.touch_list(ListKind::Grabber);
        self.touch_list(ListKind::Downloads);
        self.schedule();
    }

    /// Packages in the selection get the package priority, links the link priority.
    pub(super) fn set_priority(&mut self, sel: Selection, priority: Priority) {
        for id in self.model.selected_packages(&sel.packages) {
            if let Some(p) = self.model.package_mut(id) {
                p.priority = priority;
                self.touch_package(id);
            }
        }
        for id in self.model.selected_links(&sel.links) {
            if let Some(l) = self.model.link_mut(id) {
                l.priority = priority;
                self.touch_link(id);
            }
        }
    }

    /// Packages move within their list; links within their package, or into another
    /// package with `IntoPackage` (their files follow when its folder differs). Several
    /// items keep their relative order.
    pub(super) fn move_items(&mut self, sel: Selection, to: MoveTarget, reply: Reply) {
        if let MoveTarget::IntoPackage { package, index } = to {
            let links = self.model.expand(&sel);
            let plan = self.plan_into(&links, package);
            let mut packages: Vec<PackageId> =
                links.iter().filter_map(|l| self.model.link(*l)).map(|l| l.package_id).collect();
            packages.push(package);
            packages.sort();
            packages.dedup();
            let edit: Edit = Box::new(move |a: &mut Actor| a.move_links_into(links, package, index));
            return self.relocate(plan, packages, edit, reply);
        }
        self.reorder_items(sel, to);
        self.reply(reply);
    }

    fn reorder_items(&mut self, sel: Selection, to: MoveTarget) {
        let step = match to {
            MoveTarget::IntoPackage { .. } => return,
            MoveTarget::Top => Step::Top,
            MoveTarget::Bottom => Step::Bottom,
            MoveTarget::Up => Step::Up,
            MoveTarget::Down => Step::Down,
            MoveTarget::Before(anchor) => Step::Before(anchor),
        };
        let packages: HashSet<PackageId> = sel.packages.iter().copied().collect();
        for list in [ListKind::Grabber, ListKind::Downloads] {
            let current = self.model.list(list);
            if !current.iter().any(|p| packages.contains(p)) {
                continue;
            }
            let reordered = reorder(current, &packages, step);
            if reordered != current {
                *self.model.list_mut(list) = reordered;
                self.touch_list(list);
            }
        }
        // `Before` names a package, so it means nothing inside a package.
        if matches!(step, Step::Before(_)) {
            return;
        }
        let links: HashSet<LinkId> = sel.links.iter().copied().collect();
        let owners: Vec<PackageId> = self
            .model
            .selected_links(&sel.links)
            .iter()
            .filter_map(|l| self.model.link(*l).map(|l| l.package_id))
            .collect();
        let link_step: Step<LinkId> = match step {
            Step::Top => Step::Top,
            Step::Bottom => Step::Bottom,
            Step::Up => Step::Up,
            Step::Down | Step::Before(_) => Step::Down,
        };
        for owner in dedup(owners) {
            let Some(p) = self.model.package_mut(owner) else { continue };
            let reordered = reorder(&p.links, &links, link_step);
            if reordered != p.links {
                p.links = reordered;
                self.touch_package(owner);
            }
        }
    }

    /// Puts `links` (in the order given) into `target` at `index` among the links that
    /// stay there; packages emptied by this are removed.
    fn move_links_into(&mut self, links: Vec<LinkId>, target: PackageId, index: usize) {
        if self.model.package(target).is_none() || links.is_empty() {
            return;
        }
        let moving: HashSet<LinkId> = links.iter().copied().collect();
        let mut sources = Vec::new();
        let mut finished_arrived = false;
        for &id in &links {
            let Some(link) = self.model.link_mut(id) else { continue };
            if link.package_id != target {
                sources.push(link.package_id);
                link.package_id = target;
                finished_arrived |= link.enabled && link.state == LinkState::Finished;
                self.touch_link(id);
            }
        }
        if finished_arrived {
            self.unannounce(target);
        }
        let sources = dedup(sources);
        for &source in &sources {
            if let Some(p) = self.model.package_mut(source) {
                p.links.retain(|l| !moving.contains(l));
            }
            self.touch_package(source);
        }
        if let Some(p) = self.model.package_mut(target) {
            p.links.retain(|l| !moving.contains(l));
            let at = index.min(p.links.len());
            p.links.splice(at..at, links);
        }
        self.touch_package(target);
        self.drop_empty_packages();
        // Links leaving or arriving can complete either side. Judged when the whole
        // command is applied: a merge calls this once per package and renames after.
        self.affect(target);
        for source in sources {
            self.affect(source);
        }
    }

    /// Makes `column` the real order of `list`: its packages, and the links inside each.
    /// An unknown column changes nothing.
    pub(super) fn sort_list(&mut self, list: ListKind, column: &str, ascending: bool) {
        let Some(column) = Column::parse(column) else { return };
        let mut packages: Vec<(PackageId, Key)> = self
            .model
            .list(list)
            .iter()
            .filter_map(|id| self.model.package(*id))
            .map(|p| (p.id, sort::package_key(&self.model, p, column)))
            .collect();
        packages.sort_by(|a, b| sort::compare(&a.1, &b.1, ascending));
        let order: Vec<PackageId> = packages.into_iter().map(|(id, _)| id).collect();
        for &id in &order {
            let Some(p) = self.model.package(id) else { continue };
            let mut links: Vec<(LinkId, Key)> = p
                .links
                .iter()
                .filter_map(|l| self.model.link(*l))
                .map(|l| (l.id, sort::link_key(l, p, column)))
                .collect();
            links.sort_by(|a, b| sort::compare(&a.1, &b.1, ascending));
            let links: Vec<LinkId> = links.into_iter().map(|(id, _)| id).collect();
            if let Some(p) = self.model.package_mut(id) {
                if p.links != links {
                    p.links = links;
                    self.touch_package(id);
                }
            }
        }
        if self.model.list(list) != order {
            *self.model.list_mut(list) = order;
            self.touch_list(list);
        }
    }

    /// A new folder takes the package's files along (a running transfer continues from
    /// the moved `.part`). The patch applies as a whole once the files are in place; if
    /// any cannot move, none of it applies.
    pub(super) fn update_package(&mut self, patch: PackagePatch, reply: Reply) {
        let id = patch.id;
        if self.model.package(id).is_none() {
            return self.reply(reply);
        }
        let plan: Vec<Relocation> = match &patch.save_to {
            Some(save_to) => {
                let folder = PathBuf::from(save_to);
                self.model
                    .links_of(id)
                    .filter_map(|l| {
                        let from = self.model.target_of(l.id)?;
                        Some(Relocation { link: l.id, from, to: folder.join(&l.name) })
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        let edit: Edit = Box::new(move |a: &mut Actor| a.apply_package_patch(patch));
        self.relocate(plan, vec![id], edit, reply);
    }

    fn apply_package_patch(&mut self, patch: PackagePatch) {
        let Some(p) = self.model.package_mut(patch.id) else { return };
        if let Some(name) = patch.name.filter(|n| !n.trim().is_empty()) {
            p.name = name.trim().to_string();
        }
        if let Some(save_to) = patch.save_to {
            p.save_to = save_to;
        }
        if let Some(comment) = patch.comment {
            p.comment = comment;
        }
        if let Some(password) = patch.archive_password {
            p.archive_password = password;
        }
        if let Some(auto_extract) = patch.auto_extract {
            p.auto_extract = auto_extract;
        }
        self.touch_package(patch.id);
    }

    /// The name is made safe as a file name, and the link's file (or `.part`) is renamed
    /// with it. Like a package patch, it applies as a whole or not at all.
    pub(super) fn update_link(&mut self, patch: LinkPatch, reply: Reply) {
        let id = patch.id;
        let name = patch.name.map(|n| sanitize_file_name(&n));
        let plan: Vec<Relocation> = match (&name, self.model.target_of(id)) {
            (Some(name), Some(from)) => vec![Relocation { link: id, to: from.with_file_name(name), from }],
            _ => Vec::new(),
        };
        let comment = patch.comment;
        let edit: Edit = Box::new(move |a: &mut Actor| {
            if let Some(link) = a.model.link_mut(id) {
                if let Some(name) = name {
                    link.name = name;
                }
                if let Some(comment) = comment {
                    link.comment = comment;
                }
                a.touch_link(id);
            }
        });
        self.relocate(plan, Vec::new(), edit, reply);
    }

    /// All links of the selected packages move into the first of them (in list order),
    /// which takes `name`; the others are removed. Files of links from a package with
    /// another folder move to the first package's folder.
    pub(super) fn merge_packages(&mut self, sel: Selection, name: String, reply: Reply) {
        let selected = self.model.selected_packages(&sel.packages);
        let Some(&first) = selected.first() else { return self.reply(reply) };
        let links: Vec<LinkId> =
            selected[1..].iter().flat_map(|p| self.model.links_of(*p).map(|l| l.id)).collect();
        let plan = self.plan_into(&links, first);
        let held = selected.clone();
        let edit: Edit = Box::new(move |a: &mut Actor| a.merge_now(&selected, name));
        self.relocate(plan, held, edit, reply);
    }

    fn merge_now(&mut self, selected: &[PackageId], name: String) {
        let Some((&first, rest)) = selected.split_first() else { return };
        for &other in rest {
            let links: Vec<LinkId> = self.model.package(other).map(|p| p.links.clone()).unwrap_or_default();
            let end = self.model.package(first).map_or(0, |p| p.links.len());
            self.move_links_into(links, first, end);
        }
        if let Some(p) = self.model.package_mut(first) {
            if !name.trim().is_empty() {
                p.name = name.trim().to_string();
            }
        }
        self.touch_package(first);
    }

    /// The links (in their current order) go into a new package right after the first
    /// one's package, in the same list, with its folder, priority and archive settings.
    /// Links from a package with another folder take their files along.
    pub(super) fn split_to_new_package(&mut self, links: Vec<LinkId>, name: String, reply: Reply) {
        let links = self.model.selected_links(&links);
        let Some(home) = links.first().and_then(|l| self.model.link(*l)).map(|l| l.package_id) else {
            return self.reply(reply);
        };
        let plan = self.plan_into(&links, home);
        let mut packages: Vec<PackageId> =
            links.iter().filter_map(|l| self.model.link(*l)).map(|l| l.package_id).collect();
        packages.sort();
        packages.dedup();
        let edit: Edit = Box::new(move |a: &mut Actor| a.split_now(links, home, name));
        self.relocate(plan, packages, edit, reply);
    }

    fn split_now(&mut self, links: Vec<LinkId>, home: PackageId, name: String) {
        let Some(position) = self.model.position(home) else { return };
        let id = self.model.new_package_id();
        let Some(source) = self.model.package(home) else { return };
        let package = PackageInfo {
            id,
            list: source.list,
            name: if name.trim().is_empty() { source.name.clone() } else { name.trim().to_string() },
            save_to: source.save_to.clone(),
            comment: String::new(),
            priority: source.priority,
            archive_password: source.archive_password.clone(),
            auto_extract: source.auto_extract,
            extract_state: ExtractState::Idle,
            links: Vec::new(),
            added_at: unix_now(),
            finish_announced: false,
        };
        let list = package.list;
        self.model.insert_package(package, position + 1);
        self.touch_list(list);
        self.move_links_into(links, id, 0);
    }

    /// Where each of `links` would have to go to live in `target`'s folder.
    fn plan_into(&self, links: &[LinkId], target: PackageId) -> Vec<Relocation> {
        let Some(folder) = self.model.package(target).map(|p| PathBuf::from(&p.save_to)) else {
            return Vec::new();
        };
        links
            .iter()
            .filter_map(|&id| {
                let from = self.model.target_of(id)?;
                let to = folder.join(&self.model.link(id)?.name);
                Some(Relocation { link: id, from, to })
            })
            .collect()
    }

    /// Removes every package left without links; a package with no links has nothing
    /// to show or download.
    fn drop_empty_packages(&mut self) {
        let empty: Vec<PackageId> = self
            .model
            .all_packages()
            .filter(|p| self.model.package(*p).is_some_and(|p| p.links.is_empty()))
            .collect();
        for id in empty {
            self.drop_package(id);
        }
    }

    /// Takes a package and whatever links it still has out of the lists.
    pub(super) fn drop_package(&mut self, id: PackageId) {
        if let Some((_, links)) = self.model.remove_package(id) {
            for l in links {
                self.forget_link(l.id);
            }
            self.forget_package(id);
        }
    }
}

fn new_link(id: LinkId, package_id: PackageId, url: &Url, now: i64) -> LinkInfo {
    LinkInfo {
        id,
        package_id,
        url: url.to_string(),
        name: file_name_from_response(url, None),
        host: url.host_str().unwrap_or_default().to_ascii_lowercase(),
        size: None,
        state: LinkState::Queued,
        availability: Availability::Unknown,
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: now,
        finished_at: None,
        comment: String::new(),
    }
}

/// Where selected items go within one sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step<T> {
    Top,
    Bottom,
    Up,
    Down,
    Before(T),
}

/// `items` with the `selected` ones moved by `step`; selected items keep their order.
/// `Up`/`Down` move each selected block by one place, and a block already at the edge
/// stays. `Before` places them in front of the anchor (a selected anchor: no change).
fn reorder<T: Copy + Eq + std::hash::Hash>(items: &[T], selected: &HashSet<T>, step: Step<T>) -> Vec<T> {
    let (chosen, rest): (Vec<T>, Vec<T>) = items.iter().partition(|i| selected.contains(i));
    let mut out = items.to_vec();
    match step {
        Step::Top => out = chosen.into_iter().chain(rest).collect(),
        Step::Bottom => out = rest.into_iter().chain(chosen).collect(),
        Step::Up => {
            for i in 1..out.len() {
                if selected.contains(&out[i]) && !selected.contains(&out[i - 1]) {
                    out.swap(i, i - 1);
                }
            }
        }
        Step::Down => {
            for i in (0..out.len().saturating_sub(1)).rev() {
                if selected.contains(&out[i]) && !selected.contains(&out[i + 1]) {
                    out.swap(i, i + 1);
                }
            }
        }
        Step::Before(anchor) => {
            if let Some(at) = rest.iter().position(|i| *i == anchor) {
                out = rest[..at].iter().copied().chain(chosen).chain(rest[at..].iter().copied()).collect();
            }
        }
    }
    out
}

fn dedup<T: Copy + Eq + std::hash::Hash>(items: Vec<T>) -> Vec<T> {
    let mut seen = HashSet::new();
    items.into_iter().filter(|i| seen.insert(*i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[u64]) -> Vec<PackageId> {
        v.iter().map(|i| PackageId(*i)).collect()
    }

    fn set(v: &[u64]) -> HashSet<PackageId> {
        ids(v).into_iter().collect()
    }

    #[test]
    fn reorder_moves_blocks_and_keeps_their_order() {
        let items = ids(&[1, 2, 3, 4, 5]);
        assert_eq!(reorder(&items, &set(&[4, 2]), Step::Top), ids(&[2, 4, 1, 3, 5]));
        assert_eq!(reorder(&items, &set(&[4, 2]), Step::Bottom), ids(&[1, 3, 5, 2, 4]));
        assert_eq!(reorder(&items, &set(&[2, 3]), Step::Up), ids(&[2, 3, 1, 4, 5]));
        assert_eq!(reorder(&items, &set(&[1, 3]), Step::Up), ids(&[1, 3, 2, 4, 5]));
        assert_eq!(reorder(&items, &set(&[3, 4]), Step::Down), ids(&[1, 2, 5, 3, 4]));
        assert_eq!(reorder(&items, &set(&[5]), Step::Down), items);
        assert_eq!(reorder(&items, &set(&[5, 1]), Step::Before(PackageId(3))), ids(&[2, 1, 5, 3, 4]));
        // A selected or unknown anchor changes nothing.
        assert_eq!(reorder(&items, &set(&[3]), Step::Before(PackageId(3))), items);
        assert_eq!(reorder(&items, &set(&[2]), Step::Before(PackageId(9))), items);
    }
}
