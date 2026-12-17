//! Links and packages whose files are being worked on (moved or deleted), and the
//! commands waiting for them. Holds are counted: two jobs can hold the same link, and
//! the link is free only when both are done. A command that touches something held
//! waits; every other command runs at once.

use std::collections::{HashMap, HashSet};

use ferrofetch_shared::{LinkId, MoveTarget, PackageId, Selection};

use super::{Command, Model};

#[derive(Default)]
pub(crate) struct Holds {
    links: HashMap<LinkId, u32>,
    packages: HashMap<PackageId, u32>,
}

impl Holds {
    pub fn hold_link(&mut self, id: LinkId) {
        *self.links.entry(id).or_default() += 1;
    }

    pub fn release_link(&mut self, id: LinkId) {
        release(&mut self.links, id);
    }

    pub fn hold_package(&mut self, id: PackageId) {
        *self.packages.entry(id).or_default() += 1;
    }

    pub fn release_package(&mut self, id: PackageId) {
        release(&mut self.packages, id);
    }

    pub fn link_held(&self, id: LinkId) -> bool {
        self.links.contains_key(&id)
    }

    /// Whether a command touching `touch` must wait.
    pub fn blocks(&self, touch: &Touch) -> bool {
        touch.links.iter().any(|l| self.links.contains_key(l))
            || touch.packages.iter().any(|p| self.packages.contains_key(p))
    }
}

fn release<K: std::hash::Hash + Eq>(counts: &mut HashMap<K, u32>, id: K) {
    if let Some(n) = counts.get_mut(&id) {
        *n -= 1;
        if *n == 0 {
            counts.remove(&id);
        }
    }
}

/// What a command may change: these links, and these packages (and so their links).
#[derive(Default, Debug)]
pub(crate) struct Touch {
    pub links: HashSet<LinkId>,
    pub packages: HashSet<PackageId>,
}

impl Touch {
    pub fn overlaps(&self, other: &Touch) -> bool {
        self.links.iter().any(|l| other.links.contains(l))
            || self.packages.iter().any(|p| other.packages.contains(p))
    }

    fn add_package(&mut self, model: &Model, id: PackageId) {
        self.packages.insert(id);
        self.links.extend(model.links_of(id).map(|l| l.id));
    }

    fn add_link(&mut self, model: &Model, id: LinkId) {
        self.links.insert(id);
        if let Some(l) = model.link(id) {
            self.packages.insert(l.package_id);
        }
    }

    fn add_selection(&mut self, model: &Model, sel: &Selection) {
        for &p in &sel.packages {
            self.add_package(model, p);
        }
        for l in model.expand(sel) {
            self.add_link(model, l);
        }
    }
}

/// What `cmd` touches, or `None` for a command about the engine as a whole (start, stop,
/// settings, adding links ...), which never waits for file work.
pub(crate) fn touches(cmd: &Command, model: &Model, prompt_link: Option<LinkId>) -> Option<Touch> {
    let mut t = Touch::default();
    match cmd {
        Command::ForceStart(sel, _)
        | Command::StopItems(sel, _)
        | Command::Reset(sel, _)
        | Command::Retry(sel, _)
        | Command::Remove(sel, _, _)
        | Command::SetEnabled(sel, _, _)
        | Command::SetPriority(sel, _, _)
        | Command::Recheck(sel, _)
        | Command::Merge(sel, _, _) => t.add_selection(model, sel),
        Command::ScanPage(link, _)
        | Command::ScanDeeper(link, ..)
        | Command::CancelScan(link, _)
        | Command::DownloadAnyway(link, _) => t.add_link(model, *link),
        Command::Confirm(sel, _) => {
            if sel.packages.is_empty() && sel.links.is_empty() {
                for p in model.list(ferrofetch_shared::ListKind::Grabber).to_vec() {
                    t.add_package(model, p);
                }
            } else {
                t.add_selection(model, sel);
            }
        }
        Command::Move(sel, to, _) => {
            t.add_selection(model, sel);
            if let MoveTarget::IntoPackage { package, .. } = to {
                t.add_package(model, *package);
            }
        }
        Command::UpdatePackage(patch, _) => t.add_package(model, patch.id),
        Command::UpdateLink(patch, _) => t.add_link(model, patch.id),
        Command::Split(links, _, _) => {
            for &l in links {
                t.add_link(model, l);
            }
            let packages: Vec<PackageId> = t.packages.iter().copied().collect();
            for p in packages {
                t.add_package(model, p);
            }
        }
        Command::AnswerPrompt(..) => t.add_link(model, prompt_link?),
        _ => return None,
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_are_counted() {
        let mut h = Holds::default();
        h.hold_link(LinkId(1));
        h.hold_link(LinkId(1));
        h.release_link(LinkId(1));
        assert!(h.link_held(LinkId(1)), "one holder is still at work");
        h.release_link(LinkId(1));
        assert!(!h.link_held(LinkId(1)));
        // Releasing what is not held does not underflow.
        h.release_link(LinkId(1));
        assert!(!h.link_held(LinkId(1)));

        h.hold_package(PackageId(7));
        let touch = Touch { links: HashSet::new(), packages: HashSet::from([PackageId(7)]) };
        assert!(h.blocks(&touch));
        h.release_package(PackageId(7));
        assert!(!h.blocks(&touch));
    }
}
