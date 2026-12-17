//! Which queued links start next. Pure: it reads the model and the running counts and
//! returns ids, so the rule can be tested without any transfer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ferrofetch_shared::{LinkId, LinkInfo, LinkState, ListKind, PackageId, Priority};

use super::Model;
use crate::transfer::is_checksum_file;

/// Slot limits; zero from a hand-edited settings file is read as one, or nothing would
/// ever start.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub max_downloads: usize,
    pub max_per_host: usize,
}

impl Limits {
    pub fn new(max_downloads: u32, max_per_host: u32) -> Limits {
        Limits {
            max_downloads: (max_downloads as usize).max(1),
            max_per_host: (max_per_host as usize).max(1),
        }
    }
}

/// What is already using slots.
pub(crate) struct Busy<'a> {
    pub total: usize,
    pub per_host: &'a HashMap<String, usize>,
    /// Links that must not start now (running, or their files are being cleaned up).
    pub blocked: &'a dyn Fn(LinkId) -> bool,
    /// Files running transfers write to: a second link with the same target would write
    /// into the same `.part`, so it waits until the first is done.
    pub targets: &'a HashSet<PathBuf>,
}

/// A host's own download limit for a link (from the link's plugin), if it has one.
pub(crate) type HostCap<'a> = dyn Fn(&LinkInfo) -> Option<usize> + 'a;

/// Among enabled `Queued` links of the Downloads list, highest effective priority first
/// (`max(link, package)`), ties by list order (a package's checksum files before its
/// other links), while a total slot and a slot for the
/// link's host are free, and no other transfer writes the same file. A host's slots are
/// the lower of `limits.max_per_host` and its own limit from `host_cap`. A link that
/// cannot start is passed over, not waited for.
pub(crate) fn pick(model: &Model, busy: Busy<'_>, limits: Limits, host_cap: &HostCap<'_>) -> Vec<LinkId> {
    // Looked up once: asking the model for each link's package position would cost a
    // pass over the list per link.
    let places: HashMap<PackageId, usize> =
        model.list(ListKind::Downloads).iter().enumerate().map(|(i, p)| (*p, i)).collect();
    let mut candidates: Vec<(Priority, usize, bool, &LinkInfo)> = model
        .links_in(ListKind::Downloads)
        .filter(|l| l.enabled && l.state == LinkState::Queued && !(busy.blocked)(l.id))
        .map(|l| {
            let package = model.package(l.package_id).map_or(Priority::Default, |p| p.priority);
            let place = places.get(&l.package_id).copied().unwrap_or(usize::MAX);
            (l.priority.max(package), place, is_checksum_file(&l.name), l)
        })
        .collect();
    // Stable: equal keys keep list order. Within a package and priority, its checksum
    // files go first, so their entries are known before the files they describe start.
    candidates.sort_by_key(|c| (std::cmp::Reverse(c.0), c.1, !c.2));

    let mut total = busy.total;
    let mut per_host: HashMap<&str, usize> =
        busy.per_host.iter().map(|(h, n)| (h.as_str(), *n)).collect();
    let mut targets = busy.targets.clone();
    // Asked once per host and pass: a plugin decides its rules by host, and asking for
    // every queued link of a long list would cost a URL parse each.
    let mut host_limit: HashMap<&str, usize> = HashMap::new();
    let mut picked = Vec::new();
    for (_, _, _, link) in candidates {
        if total >= limits.max_downloads {
            break;
        }
        let (id, host) = (link.id, link.host.as_str());
        let Some(target) = model.target_of(id) else { continue };
        let limit = *host_limit.entry(host).or_insert_with(|| {
            // Zero from a plugin is read as one, like the settings' limits.
            host_cap(link).map_or(limits.max_per_host, |cap| cap.max(1).min(limits.max_per_host))
        });
        let on_host = per_host.entry(host).or_default();
        if *on_host < limit && !targets.contains(&target) {
            *on_host += 1;
            total += 1;
            targets.insert(target);
            picked.push(id);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use ferrofetch_shared::{
        Availability, ExtractState, LinkInfo, PackageId, PackageInfo,
    };

    use super::*;

    fn link(id: u64, package: u64, host: &str, priority: Priority) -> LinkInfo {
        LinkInfo {
            id: LinkId(id),
            package_id: PackageId(package),
            url: format!("http://{host}/{id}"),
            name: format!("{id}"),
            host: host.into(),
            size: None,
            state: LinkState::Queued,
            availability: Availability::Unknown,
            enabled: true,
            priority,
            resumable: None,
            checksum: None,
            bytes_loaded: 0,
            speed_bps: 0,
            eta_secs: None,
            connections: 0,
            added_at: 0,
            finished_at: None,
            comment: String::new(),
            pending_intake: None,
            scan_progress: None,
        }
    }

    fn package(id: u64, links: &[u64], priority: Priority) -> PackageInfo {
        PackageInfo {
            id: PackageId(id),
            list: ListKind::Downloads,
            name: format!("p{id}"),
            save_to: String::new(),
            comment: String::new(),
            priority,
            archive_password: None,
            auto_extract: false,
            extract_state: ExtractState::Idle,
            links: links.iter().map(|l| LinkId(*l)).collect(),
            added_at: 0,
            finish_announced: false,
            extracted: Vec::new(),
        }
    }

    fn no_cap(_: &LinkInfo) -> Option<usize> {
        None
    }

    fn ids(v: Vec<LinkId>) -> Vec<u64> {
        v.into_iter().map(|l| l.0).collect()
    }

    #[test]
    fn priority_then_order_within_limits() {
        let model = Model::new(
            vec![package(1, &[1, 2, 3], Priority::Default), package(2, &[4], Priority::Higher)],
            vec![
                link(1, 1, "a", Priority::Default),
                link(2, 1, "a", Priority::Default),
                link(3, 1, "b", Priority::Highest),
                link(4, 2, "a", Priority::Default),
            ],
            (3, 5),
        );
        let none = HashMap::new();
        let free = |_| false;
        let no_files = HashSet::new();
        let busy = || Busy { total: 0, per_host: &none, blocked: &free, targets: &no_files };
        assert_eq!(ids(pick(&model, busy(), Limits::new(2, 9), &no_cap)), [3, 4]);
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 9), &no_cap)), [3, 4, 1, 2]);
        // Host "a" has one slot: 4 takes it, 1 and 2 are passed over.
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 1), &no_cap)), [3, 4]);
        // Slots already in use count, and blocked links are skipped.
        let a_busy = HashMap::from([("a".to_string(), 1)]);
        let blocked = |l: LinkId| l == LinkId(3);
        let busy = Busy { total: 1, per_host: &a_busy, blocked: &blocked, targets: &no_files };
        assert_eq!(ids(pick(&model, busy, Limits::new(3, 2), &no_cap)), [4]);
    }

    #[test]
    fn one_transfer_per_target_file() {
        // Links 1 and 2 have the same name in the same folder.
        let mut same = link(2, 1, "a", Priority::Default);
        same.name = "1".into();
        let model = Model::new(
            vec![package(1, &[1, 2, 3], Priority::Default)],
            vec![link(1, 1, "a", Priority::Default), same, link(3, 1, "a", Priority::Default)],
            (2, 4),
        );
        let none = HashMap::new();
        let free = |_| false;
        let no_files = HashSet::new();
        let busy = Busy { total: 0, per_host: &none, blocked: &free, targets: &no_files };
        assert_eq!(ids(pick(&model, busy, Limits::new(9, 9), &no_cap)), [1, 3]);
        let in_use = HashSet::from([PathBuf::from("1")]);
        let busy = Busy { total: 1, per_host: &none, blocked: &free, targets: &in_use };
        assert_eq!(ids(pick(&model, busy, Limits::new(9, 9), &no_cap)), [3]);
    }

    #[test]
    fn host_cap_is_the_lower_limit() {
        let model = Model::new(
            vec![package(1, &[1, 2, 3, 4], Priority::Default)],
            vec![
                link(1, 1, "a", Priority::Default),
                link(2, 1, "a", Priority::Default),
                link(3, 1, "b", Priority::Default),
                link(4, 1, "b", Priority::Default),
            ],
            (2, 5),
        );
        let none = HashMap::new();
        let free = |_| false;
        let no_files = HashSet::new();
        let busy = || Busy { total: 0, per_host: &none, blocked: &free, targets: &no_files };
        let a_one = |l: &LinkInfo| (l.host == "a").then_some(1);
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 2), &a_one)), [1, 3, 4]);
        // The settings' limit stays the ceiling, and a zero from a plugin reads as one.
        let generous = |_: &LinkInfo| Some(5);
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 1), &generous)), [1, 3]);
        let zero = |_: &LinkInfo| Some(0);
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 2), &zero)), [1, 3]);
    }

    #[test]
    fn checksum_files_go_first_within_their_package_and_priority() {
        let named = |id: u64, package: u64, name: &str, priority: Priority| LinkInfo {
            name: name.into(),
            ..link(id, package, "a", priority)
        };
        let model = Model::new(
            vec![package(1, &[1, 2, 3], Priority::Default), package(2, &[4, 5], Priority::Default)],
            vec![
                named(1, 1, "a.bin", Priority::Default),
                named(2, 1, "b.bin", Priority::Default),
                named(3, 1, "x.SFV", Priority::Default),
                named(4, 2, "c.bin", Priority::Default),
                named(5, 2, "y.md5", Priority::Default),
            ],
            (3, 6),
        );
        let none = HashMap::new();
        let free = |_| false;
        let no_files = HashSet::new();
        let busy = || Busy { total: 0, per_host: &none, blocked: &free, targets: &no_files };
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 9), &no_cap)), [3, 1, 2, 5, 4]);
        // Priority still comes first: a higher link of the package goes before its
        // checksum file, and package order still holds between packages.
        let mut model = model;
        model.link_mut(LinkId(2)).unwrap().priority = Priority::Highest;
        assert_eq!(ids(pick(&model, busy(), Limits::new(9, 9), &no_cap)), [2, 3, 1, 5, 4]);
    }

    #[test]
    fn zero_limits_read_as_one() {
        let l = Limits::new(0, 0);
        assert_eq!((l.max_downloads, l.max_per_host), (1, 1));
    }
}
