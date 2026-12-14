//! Finding a list's package by name and folder, and the link names already taken in a
//! package, without scanning the whole list for every link: built once per change and
//! kept up to date while it runs, so placing a paste of thousands of links stays linear.

use std::collections::{HashMap, HashSet};

use ferrofetch_shared::{LinkId, ListKind, PackageId, PackageInfo};

use super::Model;
use crate::constants::FIRST_COPY_NUMBER;
use crate::packaging::numbered_name;

pub(super) struct Grouper {
    /// (name in lower case, folder) of each package of the list; the first package wins
    /// when two share both, as in the list's order.
    by_key: HashMap<(String, String), PackageId>,
    /// Link names taken per package, filled the first time a package is asked about.
    names: HashMap<PackageId, NameSet>,
    /// Links that left a package during this change. Taken out of its order in one pass
    /// at the end (`leavers`): one pass per link would be quadratic for a big package.
    leaving: HashMap<PackageId, HashSet<LinkId>>,
}

impl Grouper {
    pub fn new(model: &Model, list: ListKind) -> Grouper {
        let mut by_key = HashMap::new();
        for p in model.list(list).iter().filter_map(|id| model.package(*id)) {
            by_key.entry(key(&p.name, &p.save_to)).or_insert(p.id);
        }
        Grouper { by_key, names: HashMap::new(), leaving: HashMap::new() }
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
        self.names_of(model, package).take(wanted)
    }

    /// The link named `name` leaves `package` (or is renamed): its name is free again.
    pub fn release_name(&mut self, model: &Model, package: PackageId, name: &str) {
        self.names_of(model, package).taken.remove(&name.to_lowercase());
    }

    /// `link` has left `package`'s order (its `package_id` already says where it is now,
    /// or it is gone from the model).
    pub fn leave(&mut self, package: PackageId, link: LinkId) {
        self.leaving.entry(package).or_default().insert(link);
    }

    /// The links that left each package during this change, for taking out in one pass.
    pub fn leavers(&mut self) -> HashMap<PackageId, HashSet<LinkId>> {
        std::mem::take(&mut self.leaving)
    }

    fn names_of(&mut self, model: &Model, package: PackageId) -> &mut NameSet {
        let leaving = self.leaving.get(&package);
        self.names.entry(package).or_insert_with(|| NameSet {
            taken: model
                .links_of(package)
                .filter(|l| l.package_id == package && !leaving.is_some_and(|s| s.contains(&l.id)))
                .map(|l| l.name.to_lowercase())
                .collect(),
            next: HashMap::new(),
        })
    }
}

/// The names taken in one package (lower case: Windows sees `A.zip` and `a.zip` as one
/// file), and per wanted name the copy number to try next, so the thousandth link of one
/// name does not try the 999 numbers before it again.
struct NameSet {
    taken: HashSet<String>,
    next: HashMap<String, u32>,
}

impl NameSet {
    fn take(&mut self, wanted: &str) -> String {
        let lower = wanted.to_lowercase();
        let name = if self.taken.contains(&lower) {
            let mut n = self.next.get(&lower).copied().unwrap_or(FIRST_COPY_NUMBER);
            let mut candidate = numbered_name(wanted, n);
            while self.taken.contains(&candidate.to_lowercase()) {
                n += 1;
                candidate = numbered_name(wanted, n);
            }
            // A number freed later is not reused; the names stay unique either way.
            self.next.insert(lower, n + 1);
            candidate
        } else {
            wanted.to_string()
        };
        self.taken.insert(name.to_lowercase());
        name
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

/// Where auto add puts link `id` of paste `paste` in a Downloads package: among the
/// links at the end that came from the same paste, in id (paste) order, and after every
/// link that did not. Checks of one paste finish in any order; this keeps the paste's
/// order without moving it in front of links that were there before.
pub(super) fn insert_for_paste(
    links: &mut Vec<LinkId>,
    id: LinkId,
    paste: Option<u64>,
    paste_of: impl Fn(LinkId) -> Option<u64>,
) {
    let mut at = links.len();
    if paste.is_some() {
        while at > 0 && links[at - 1] > id && paste_of(links[at - 1]) == paste {
            at -= 1;
        }
    }
    links.insert(at, id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::{ExtractState, Priority};

    fn empty_package(id: u64) -> PackageInfo {
        PackageInfo {
            id: PackageId(id),
            list: ListKind::Grabber,
            name: "p".into(),
            save_to: String::new(),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: None,
            auto_extract: false,
            extract_state: ExtractState::Idle,
            links: Vec::new(),
            added_at: 0,
            finish_announced: false,
            extracted: Vec::new(),
        }
    }

    /// Hosters often serve every file as `download?id=N`: thousands of links with one
    /// name in one package. Naming them must not try every taken number again.
    #[test]
    fn many_links_of_one_name_are_named_in_linear_time() {
        const N: usize = 100_000;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let model = Model::new(vec![empty_package(1)], Vec::new(), (2, 1));
            let mut grouper = Grouper::new(&model, ListKind::Grabber);
            let names: Vec<String> = (0..N).map(|_| grouper.take_name(&model, PackageId(1), "download")).collect();
            let _ = tx.send(names);
        });
        // Generous: only a hang (quadratic naming) misses it.
        let names = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("naming took too long");
        assert_eq!(names[0], "download");
        assert_eq!(names[1], "download (2)");
        assert_eq!(names[N - 1], format!("download ({N})"));
        let distinct: HashSet<&String> = names.iter().collect();
        assert_eq!(distinct.len(), N);
    }

    #[test]
    fn auto_add_keeps_a_paste_together_and_after_others() {
        let ids = |v: &[u64]| v.iter().map(|i| LinkId(*i)).collect::<Vec<_>>();
        // Links 10..=19 are paste 1, 20.. paste 2; 1..=9 came before this session.
        let paste_of = |l: LinkId| match l.0 {
            10..=19 => Some(1),
            20.. => Some(2),
            _ => None,
        };
        // Paste 1 arrives out of order after older links the user sorted.
        let mut links = ids(&[9, 2, 12, 13]);
        insert_for_paste(&mut links, LinkId(11), Some(1), paste_of);
        assert_eq!(links, ids(&[9, 2, 11, 12, 13]));
        // A late link of paste 1 goes after paste 2's links already there.
        let mut links = ids(&[10, 20, 21]);
        insert_for_paste(&mut links, LinkId(11), Some(1), paste_of);
        assert_eq!(links, ids(&[10, 20, 21, 11]));
        // Without a known paste: at the end.
        let mut links = ids(&[10, 20]);
        insert_for_paste(&mut links, LinkId(3), None, paste_of);
        assert_eq!(links, ids(&[10, 20, 3]));
    }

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
