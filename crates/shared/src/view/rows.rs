//! The tree table's rows: which packages and links are shown and in what order, what a
//! package row sums up from its links, and what the search box matches.

use std::collections::{HashMap, HashSet};

use crate::{ExtractState, LinkId, LinkInfo, LinkState, PackageId, PackageInfo};

/// One row of the tree table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowRef {
    Package(PackageId),
    Link(LinkId),
}

/// The rows of one list: each package in `order`, followed by its links when it is
/// expanded. `visible` filters links (the search); a package is shown while any of its
/// links is visible. Packages missing from `pkgs` are skipped.
pub fn flatten(
    order: &[PackageId],
    pkgs: &HashMap<PackageId, PackageInfo>,
    expanded: &HashSet<PackageId>,
    visible: &dyn Fn(LinkId) -> bool,
) -> Vec<RowRef> {
    let mut rows = Vec::with_capacity(order.len());
    for id in order {
        let Some(p) = pkgs.get(id) else { continue };
        let open = expanded.contains(id);
        // A package without links has nothing to hide; the engine drops such packages,
        // but one shown for a moment must not vanish under an empty search.
        if p.links.is_empty() {
            rows.push(RowRef::Package(*id));
            continue;
        }
        if !open {
            if p.links.iter().any(|l| visible(*l)) {
                rows.push(RowRef::Package(*id));
            }
            continue;
        }
        let at = rows.len();
        rows.extend(
            p.links
                .iter()
                .copied()
                .filter(|l| visible(*l))
                .map(RowRef::Link),
        );
        if rows.len() > at {
            rows.insert(at, RowRef::Package(*id));
        }
    }
    rows
}

/// What a package row shows for its links taken together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageStatus {
    Extracting {
        percent: u8,
    },
    ExtractFailed {
        reason: String,
    },
    NeedsPassword,
    Downloading,
    /// The shortest wait among its links.
    Waiting {
        seconds_left: u32,
    },
    NeedsInput,
    Checking,
    Queued,
    /// Every enabled link is finished.
    Finished,
    /// Finished, and its archives are unpacked.
    Extracted,
    Failed,
    Stopped,
    Skipped,
    Offline,
    /// No link of it is enabled.
    Disabled,
}

/// A package's figures, summed from its links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rollup {
    /// The sum of the sizes; `None` while any link's size is unknown.
    pub size: Option<u64>,
    pub loaded: u64,
    pub speed: u64,
    /// The longest remaining time of its links; `None` when none has one.
    pub eta: Option<u64>,
    /// Loaded of size; `None` while the size is unknown.
    pub percent: Option<u8>,
    pub connections: u32,
    /// Each host once, in the order the links name them.
    pub hosts: Vec<String>,
    pub status: PackageStatus,
}

/// Sums `links` (the package's links) into what the package row shows.
pub fn package_rollup(p: &PackageInfo, links: &[&LinkInfo]) -> Rollup {
    let mut builder = RollupBuilder::new();
    for link in links {
        builder.add(link);
    }
    builder.finish(p)
}

/// Builds a `Rollup` one link at a time, so a caller holding the links in separate
/// cells (signals) need not gather or copy them first.
#[derive(Clone, Debug)]
pub struct RollupBuilder {
    /// `None` once any size is unknown.
    size: Option<u64>,
    loaded: u64,
    speed: u64,
    eta: Option<u64>,
    connections: u32,
    hosts: Vec<String>,
    /// What the enabled links are doing, for the status.
    enabled: usize,
    finished: usize,
    downloading: bool,
    shortest_wait: Option<u32>,
    needs_input: bool,
    checking: bool,
    queued: bool,
    failed: bool,
    stopped: bool,
    skipped: bool,
}

impl Default for RollupBuilder {
    fn default() -> Self {
        Self {
            size: Some(0),
            loaded: 0,
            speed: 0,
            eta: None,
            connections: 0,
            hosts: Vec::new(),
            enabled: 0,
            finished: 0,
            downloading: false,
            shortest_wait: None,
            needs_input: false,
            checking: false,
            queued: false,
            failed: false,
            stopped: false,
            skipped: false,
        }
    }
}

impl RollupBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, link: &LinkInfo) {
        self.size = self.size.zip(link.size).map(|(a, b)| a + b);
        self.loaded += link.bytes_loaded;
        self.speed += link.speed_bps;
        self.eta = self.eta.max(link.eta_secs);
        self.connections += u32::from(link.connections);
        if !self.hosts.contains(&link.host) {
            self.hosts.push(link.host.clone());
        }
        if !link.enabled {
            return;
        }
        self.enabled += 1;
        match &link.state {
            LinkState::Downloading => self.downloading = true,
            LinkState::Waiting { seconds_left } => {
                self.shortest_wait = Some(
                    self.shortest_wait
                        .map_or(*seconds_left, |s| s.min(*seconds_left)),
                )
            }
            LinkState::NeedsInput { .. } => self.needs_input = true,
            LinkState::Checking => self.checking = true,
            LinkState::Queued => self.queued = true,
            LinkState::Finished => self.finished += 1,
            LinkState::Failed { .. } => self.failed = true,
            LinkState::Stopped => self.stopped = true,
            LinkState::Skipped { .. } => self.skipped = true,
            LinkState::Offline => {}
        }
    }

    /// The roll-up of the links added, for package `p`.
    pub fn finish(self, p: &PackageInfo) -> Rollup {
        let status = self.status(p);
        Rollup {
            size: self.size,
            loaded: self.loaded,
            speed: self.speed,
            eta: self.eta,
            percent: super::format::percent(self.loaded, self.size),
            connections: self.connections,
            hosts: self.hosts,
            status,
        }
    }

    /// Extraction first (it is what happens to a finished package), then the most
    /// active state among the enabled links, then how they ended.
    fn status(&self, p: &PackageInfo) -> PackageStatus {
        match &p.extract_state {
            ExtractState::Extracting { percent } => {
                return PackageStatus::Extracting { percent: *percent }
            }
            ExtractState::NeedsPassword { .. } => return PackageStatus::NeedsPassword,
            ExtractState::Failed { reason } => {
                return PackageStatus::ExtractFailed {
                    reason: reason.clone(),
                }
            }
            ExtractState::Idle | ExtractState::Done => {}
        }
        if self.enabled == 0 {
            PackageStatus::Disabled
        } else if self.downloading {
            PackageStatus::Downloading
        } else if let Some(seconds_left) = self.shortest_wait {
            PackageStatus::Waiting { seconds_left }
        } else if self.needs_input {
            PackageStatus::NeedsInput
        } else if self.checking {
            PackageStatus::Checking
        } else if self.finished == self.enabled {
            if p.extract_state == ExtractState::Done {
                PackageStatus::Extracted
            } else {
                PackageStatus::Finished
            }
        } else if self.queued {
            PackageStatus::Queued
        } else if self.failed {
            PackageStatus::Failed
        } else if self.stopped {
            PackageStatus::Stopped
        } else if self.skipped {
            PackageStatus::Skipped
        } else {
            PackageStatus::Offline
        }
    }
}

/// Whether the search text `needle` finds `link`: case-insensitive, in the link's name,
/// host, URL or comment, or in its package's name or comment (a package that matches
/// shows all its links). An empty or blank needle finds everything.
pub fn matches_search(link: &LinkInfo, pkg: &PackageInfo, needle: &str) -> bool {
    link_matches(link, needle) || package_matches(pkg, needle)
}

/// Whether `needle` is in the link's own text (name, host, URL, comment), case
/// ignored. A blank needle finds everything.
pub fn link_matches(link: &LinkInfo, needle: &str) -> bool {
    contains_any(&[&link.name, &link.host, &link.url, &link.comment], needle)
}

/// Whether `needle` is in the package's own name or comment.
pub fn package_matches(pkg: &PackageInfo, needle: &str) -> bool {
    contains_any(&[&pkg.name, &pkg.comment], needle)
}

/// Case-insensitive; a blank needle is in everything.
fn contains_any(fields: &[&String], needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return true;
    }
    let needle = needle.to_lowercase();
    fields.iter().any(|f| f.to_lowercase().contains(&needle))
}

/// The links of `pkg` the search `needle` shows, in the package's order, or `None`
/// when it shows them all (no search, or the package's own name or comment matches).
/// `link_matches(id)` says whether one link's own text matches.
pub fn shown_links(
    pkg: &PackageInfo,
    needle: &str,
    link_matches: &dyn Fn(LinkId) -> bool,
) -> Option<Vec<LinkId>> {
    if needle.trim().is_empty() || package_matches(pkg, needle) {
        return None;
    }
    let shown: Vec<LinkId> = pkg
        .links
        .iter()
        .copied()
        .filter(|l| link_matches(*l))
        .collect();
    (shown.len() != pkg.links.len()).then_some(shown)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Availability, ListKind, Priority};

    pub fn link(id: u64, package: u64) -> LinkInfo {
        LinkInfo {
            id: LinkId(id),
            package_id: PackageId(package),
            url: format!("https://host{id}.example/file{id}.bin"),
            name: format!("file{id}.bin"),
            host: format!("host{id}.example"),
            size: Some(100),
            state: LinkState::Queued,
            availability: Availability::Online,
            enabled: true,
            priority: Priority::Default,
            resumable: None,
            checksum: None,
            bytes_loaded: 0,
            speed_bps: 0,
            eta_secs: None,
            connections: 0,
            added_at: id as i64,
            finished_at: None,
            comment: String::new(),
            pending_intake: None,
            scan_progress: None,
        }
    }

    pub fn package(id: u64, links: &[u64]) -> PackageInfo {
        PackageInfo {
            id: PackageId(id),
            list: ListKind::Downloads,
            name: format!("package {id}"),
            save_to: format!("C:/dl/{id}"),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: None,
            auto_extract: true,
            extract_state: ExtractState::Idle,
            links: links.iter().map(|l| LinkId(*l)).collect(),
            added_at: id as i64,
            finish_announced: false,
            extracted: Vec::new(),
        }
    }

    fn p(id: u64) -> RowRef {
        RowRef::Package(PackageId(id))
    }

    fn l(id: u64) -> RowRef {
        RowRef::Link(LinkId(id))
    }

    #[test]
    fn flatten_hides_collapsed_and_filtered() {
        let pkgs: HashMap<PackageId, PackageInfo> = [
            (PackageId(1), package(1, &[11, 12, 13])),
            (PackageId(2), package(2, &[21, 22])),
            (PackageId(3), package(3, &[31])),
        ]
        .into_iter()
        .collect();
        let order = [PackageId(2), PackageId(1), PackageId(3), PackageId(9)];
        let all = |_: LinkId| true;

        // Collapsed packages show only themselves; an unknown id is skipped.
        let none = HashSet::new();
        assert_eq!(flatten(&order, &pkgs, &none, &all), vec![p(2), p(1), p(3)]);

        // Expanded ones are followed by their links in the package's order.
        let expanded: HashSet<PackageId> = [PackageId(1)].into_iter().collect();
        assert_eq!(
            flatten(&order, &pkgs, &expanded, &all),
            vec![p(2), p(1), l(11), l(12), l(13), p(3)]
        );

        // Filtered: hidden links go, and a package with no visible link goes too.
        let only = |id: LinkId| id == LinkId(12) || id == LinkId(21);
        assert_eq!(
            flatten(&order, &pkgs, &expanded, &only),
            vec![p(2), p(1), l(12)]
        );
    }

    #[test]
    fn rollup_sums_and_picks_status() {
        let pkg = package(1, &[1, 2, 3]);
        let mut a = link(1, 1);
        let mut b = link(2, 1);
        let mut c = link(3, 1);
        a.host = "one.example".into();
        b.host = "two.example".into();
        c.host = "one.example".into();
        a.size = Some(1000);
        b.size = Some(3000);
        c.size = Some(1000);
        a.bytes_loaded = 500;
        b.bytes_loaded = 1500;
        a.state = LinkState::Downloading;
        b.state = LinkState::Downloading;
        a.speed_bps = 10;
        b.speed_bps = 30;
        a.eta_secs = Some(50);
        b.eta_secs = Some(80);
        a.connections = 2;
        b.connections = 3;
        let r = package_rollup(&pkg, &[&a, &b, &c]);
        assert_eq!(r.size, Some(5000));
        assert_eq!(r.loaded, 2000);
        assert_eq!(r.speed, 40);
        assert_eq!(r.eta, Some(80));
        assert_eq!(r.percent, Some(40));
        assert_eq!(r.connections, 5);
        assert_eq!(
            r.hosts,
            vec!["one.example".to_string(), "two.example".to_string()]
        );
        assert_eq!(r.status, PackageStatus::Downloading);

        // An unknown size makes the total and the percentage unknown.
        c.size = None;
        let r = package_rollup(&pkg, &[&a, &b, &c]);
        assert_eq!((r.size, r.percent), (None, None));

        // The most active state wins; disabled links do not count.
        let mut idle = [link(1, 1), link(2, 1), link(3, 1)];
        idle[0].state = LinkState::Finished;
        idle[1].state = LinkState::Waiting { seconds_left: 30 };
        idle[2].state = LinkState::Downloading;
        idle[2].enabled = false;
        let refs: Vec<&LinkInfo> = idle.iter().collect();
        assert_eq!(
            package_rollup(&pkg, &refs).status,
            PackageStatus::Waiting { seconds_left: 30 }
        );

        // All enabled links finished: finished, or extracted once unpacked.
        idle[1].state = LinkState::Finished;
        let refs: Vec<&LinkInfo> = idle.iter().collect();
        assert_eq!(package_rollup(&pkg, &refs).status, PackageStatus::Finished);
        let mut done = pkg.clone();
        done.extract_state = ExtractState::Done;
        assert_eq!(
            package_rollup(&done, &refs).status,
            PackageStatus::Extracted
        );

        // Extraction under way or stuck says so before anything else.
        let mut busy = pkg.clone();
        busy.extract_state = ExtractState::Extracting { percent: 40 };
        assert_eq!(
            package_rollup(&busy, &refs).status,
            PackageStatus::Extracting { percent: 40 }
        );
        busy.extract_state = ExtractState::NeedsPassword { prompt_id: 3 };
        assert_eq!(
            package_rollup(&busy, &refs).status,
            PackageStatus::NeedsPassword
        );
        busy.extract_state = ExtractState::Failed {
            reason: "CRC".into(),
        };
        assert_eq!(
            package_rollup(&busy, &refs).status,
            PackageStatus::ExtractFailed {
                reason: "CRC".into()
            }
        );

        // Some finished, one failed: failed. Some still queued: queued.
        idle[1].state = LinkState::Failed { reason: "x".into() };
        let refs: Vec<&LinkInfo> = idle.iter().collect();
        assert_eq!(package_rollup(&pkg, &refs).status, PackageStatus::Failed);
        idle[1].state = LinkState::Queued;
        let refs: Vec<&LinkInfo> = idle.iter().collect();
        assert_eq!(package_rollup(&pkg, &refs).status, PackageStatus::Queued);

        // Nothing enabled.
        for link in &mut idle {
            link.enabled = false;
        }
        let refs: Vec<&LinkInfo> = idle.iter().collect();
        assert_eq!(package_rollup(&pkg, &refs).status, PackageStatus::Disabled);
    }

    // The slice-based roll-up this module had before the builder: the builder must
    // give the same answer for every mix of states.
    fn reference_rollup(p: &PackageInfo, links: &[&LinkInfo]) -> Rollup {
        let size = links.iter().map(|l| l.size).sum::<Option<u64>>();
        let loaded = links.iter().map(|l| l.bytes_loaded).sum();
        let mut hosts: Vec<String> = Vec::new();
        for link in links {
            if !hosts.contains(&link.host) {
                hosts.push(link.host.clone());
            }
        }
        Rollup {
            size,
            loaded,
            speed: links.iter().map(|l| l.speed_bps).sum(),
            eta: links.iter().filter_map(|l| l.eta_secs).max(),
            percent: crate::view::format::percent(loaded, size),
            connections: links.iter().map(|l| u32::from(l.connections)).sum(),
            hosts,
            status: reference_status(p, links),
        }
    }

    /// Extraction first (it is what happens to a finished package), then the most active
    /// state among the enabled links, then how they ended.
    fn reference_status(p: &PackageInfo, links: &[&LinkInfo]) -> PackageStatus {
        match &p.extract_state {
            ExtractState::Extracting { percent } => {
                return PackageStatus::Extracting { percent: *percent }
            }
            ExtractState::NeedsPassword { .. } => return PackageStatus::NeedsPassword,
            ExtractState::Failed { reason } => {
                return PackageStatus::ExtractFailed {
                    reason: reason.clone(),
                }
            }
            ExtractState::Idle | ExtractState::Done => {}
        }
        let enabled: Vec<&LinkState> = links
            .iter()
            .filter(|l| l.enabled)
            .map(|l| &l.state)
            .collect();
        if enabled.is_empty() {
            return PackageStatus::Disabled;
        }
        let any = |f: fn(&LinkState) -> bool| enabled.iter().any(|s| f(s));
        if any(|s| *s == LinkState::Downloading) {
            return PackageStatus::Downloading;
        }
        let shortest_wait = enabled
            .iter()
            .filter_map(|s| match s {
                LinkState::Waiting { seconds_left } => Some(*seconds_left),
                _ => None,
            })
            .min();
        if let Some(seconds_left) = shortest_wait {
            return PackageStatus::Waiting { seconds_left };
        }
        if any(|s| matches!(s, LinkState::NeedsInput { .. })) {
            return PackageStatus::NeedsInput;
        }
        if any(|s| *s == LinkState::Checking) {
            return PackageStatus::Checking;
        }
        if enabled.iter().all(|s| **s == LinkState::Finished) {
            return if p.extract_state == ExtractState::Done {
                PackageStatus::Extracted
            } else {
                PackageStatus::Finished
            };
        }
        if any(|s| *s == LinkState::Queued) {
            return PackageStatus::Queued;
        }
        if any(|s| matches!(s, LinkState::Failed { .. })) {
            return PackageStatus::Failed;
        }
        if any(|s| *s == LinkState::Stopped) {
            return PackageStatus::Stopped;
        }
        if any(|s| matches!(s, LinkState::Skipped { .. })) {
            return PackageStatus::Skipped;
        }
        PackageStatus::Offline
    }
    #[test]
    fn rollup_built_link_by_link_is_the_same() {
        let pkg = package(1, &[1, 2, 3, 4]);
        let states = [
            LinkState::Downloading,
            LinkState::Waiting { seconds_left: 9 },
            LinkState::Waiting { seconds_left: 4 },
            LinkState::Finished,
            LinkState::Queued,
            LinkState::Failed { reason: "x".into() },
            LinkState::Stopped,
            LinkState::Skipped { reason: "y".into() },
            LinkState::Offline,
            LinkState::Checking,
            LinkState::NeedsInput { prompt_id: 1 },
        ];
        // Every pair of states, sizes known and not, enabled and not, two hosts.
        for (i, a) in states.iter().enumerate() {
            for (j, b) in states.iter().enumerate() {
                let mut x = link(1, 1);
                let mut y = link(2, 1);
                let mut z = link(3, 1);
                x.state = a.clone();
                y.state = b.clone();
                z.state = LinkState::Finished;
                x.host = "a.example".into();
                y.host = "b.example".into();
                z.host = "a.example".into();
                x.bytes_loaded = 10;
                y.speed_bps = 7;
                y.eta_secs = Some(i as u64);
                x.eta_secs = Some(j as u64);
                x.connections = 2;
                y.size = if i % 3 == 0 { None } else { Some(400) };
                z.enabled = j % 2 == 0;
                for extract in [ExtractState::Idle, ExtractState::Done] {
                    let mut p = pkg.clone();
                    p.extract_state = extract;
                    let mut built = RollupBuilder::new();
                    for l in [&x, &y, &z] {
                        built.add(l);
                    }
                    assert_eq!(
                        built.finish(&p),
                        reference_rollup(&p, &[&x, &y, &z]),
                        "{a:?} {b:?}"
                    );
                }
            }
        }
        // No links at all.
        assert_eq!(
            RollupBuilder::new().finish(&pkg),
            reference_rollup(&pkg, &[])
        );
    }

    #[test]
    fn shown_links_of_a_package() {
        let mut pkg = package(1, &[1, 2, 3]);
        let links: HashMap<LinkId, LinkInfo> = [1, 2, 3]
            .map(|i| (LinkId(i), link(i, 1)))
            .into_iter()
            .collect();
        let by_text = |needle: &'static str| {
            let links = &links;
            move |id: LinkId| links.get(&id).is_some_and(|l| link_matches(l, needle))
        };
        // No search: everything is shown.
        assert_eq!(shown_links(&pkg, "  ", &by_text("  ")), None);
        // Some links match: just those, in the package's order.
        pkg.links = vec![LinkId(3), LinkId(1), LinkId(2)];
        let some = |id: LinkId| id != LinkId(2);
        assert_eq!(
            shown_links(&pkg, "file", &some),
            Some(vec![LinkId(3), LinkId(1)])
        );
        // Every link matches: the package is shown whole.
        assert_eq!(shown_links(&pkg, "file", &by_text("FILE")), None);
        // The package's own name matches: whole, whatever its links say.
        pkg.name = "Holiday photos".into();
        assert_eq!(shown_links(&pkg, "holiday", &|_| false), None);
        pkg.comment = "for grandma".into();
        assert_eq!(shown_links(&pkg, "GRANDMA", &|_| false), None);
        // Nothing matches (the package would not be shown at all).
        assert_eq!(shown_links(&pkg, "ubuntu", &|_| false), Some(vec![]));
        // link_matches looks at the link's own fields only.
        let mut l = link(9, 1);
        l.comment = "Zebra".into();
        assert!(link_matches(&l, "zebra"));
        assert!(link_matches(&l, "host9.example"));
        assert!(!link_matches(&l, "package"));
        assert!(link_matches(&l, ""));
    }

    #[test]
    fn search_matches_fields() {
        let mut pkg = package(1, &[7]);
        let mut a = link(7, 1);
        a.name = "Holiday-Photos.rar".into();
        a.host = "files.example.net".into();
        a.url = "https://files.example.net/abc/Holiday-Photos.rar?token=QWERTY".into();
        a.comment = "for grandma".into();
        assert!(matches_search(&a, &pkg, ""));
        assert!(matches_search(&a, &pkg, "   "));
        assert!(matches_search(&a, &pkg, "holiday"));
        assert!(matches_search(&a, &pkg, "EXAMPLE.NET"));
        assert!(matches_search(&a, &pkg, "qwerty"));
        assert!(matches_search(&a, &pkg, "Grandma"));
        assert!(matches_search(&a, &pkg, " photos "));
        assert!(!matches_search(&a, &pkg, "ubuntu"));
        // The package's name or comment finds all its links.
        pkg.name = "Ubuntu ISO".into();
        assert!(matches_search(&a, &pkg, "ubuntu"));
        pkg.comment = "work stuff".into();
        assert!(matches_search(&a, &pkg, "WORK"));
        // Non-ASCII case folding.
        a.name = "Übersicht.pdf".into();
        assert!(matches_search(&a, &pkg, "übersicht"));
    }
}
