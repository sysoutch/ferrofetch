//! The list columns and how each one orders links and packages. The engine sorts a
//! list for real (`sort_list`); these are the same rules (see `ferrofetch-core`'s
//! `queue/sort.rs`), here so the in-browser mock sorts exactly like the engine and the
//! rules are tested on the host.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::{Availability, LinkInfo, LinkState, PackageInfo, Priority};

/// A column of the tree table. Serialises to the name `sort_list` accepts.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Name,
    Size,
    Host,
    Status,
    /// The Link Grabber's check result.
    Availability,
    Speed,
    Eta,
    Loaded,
    Connections,
    Priority,
    SaveTo,
    Added,
    Finished,
    Comment,
}

impl Column {
    /// Every column, in their default order.
    pub const ALL: [Column; 14] = [
        Column::Name,
        Column::Size,
        Column::Loaded,
        Column::Host,
        Column::Status,
        Column::Availability,
        Column::Speed,
        Column::Eta,
        Column::Connections,
        Column::Priority,
        Column::SaveTo,
        Column::Added,
        Column::Finished,
        Column::Comment,
    ];

    /// The name `sort_list` takes.
    pub fn name(self) -> &'static str {
        match self {
            Column::Name => "name",
            Column::Size => "size",
            Column::Host => "host",
            Column::Status => "status",
            Column::Availability => "availability",
            Column::Speed => "speed",
            Column::Eta => "eta",
            Column::Loaded => "loaded",
            Column::Connections => "connections",
            Column::Priority => "priority",
            Column::SaveTo => "save_to",
            Column::Added => "added",
            Column::Finished => "finished",
            Column::Comment => "comment",
        }
    }

    /// The column with this `name`, if there is one.
    pub fn parse(name: &str) -> Option<Column> {
        Column::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// A value to sort by. `Number(None)` is unknown (a size not learned yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SortKey {
    Text(String),
    Number(Option<i128>),
}

impl SortKey {
    /// Known values in the asked direction; unknown values always after them, so an
    /// unknown size never pretends to be the smallest or the largest.
    pub fn compare(&self, other: &SortKey, ascending: bool) -> Ordering {
        let directed = |o: Ordering| if ascending { o } else { o.reverse() };
        match (self, other) {
            (SortKey::Text(a), SortKey::Text(b)) => directed(a.cmp(b)),
            (SortKey::Number(Some(a)), SortKey::Number(Some(b))) => directed(a.cmp(b)),
            (SortKey::Number(None), SortKey::Number(Some(_))) => Ordering::Greater,
            (SortKey::Number(Some(_)), SortKey::Number(None)) => Ordering::Less,
            _ => Ordering::Equal,
        }
    }
}

/// Most active first, so an ascending status sort shows what is happening at the top.
pub fn status_rank(state: &LinkState) -> u8 {
    match state {
        LinkState::Downloading => 0,
        LinkState::Waiting { .. } => 1,
        LinkState::NeedsInput { .. } => 2,
        LinkState::Checking => 3,
        LinkState::Queued => 4,
        LinkState::Stopped => 5,
        LinkState::Failed { .. } => 6,
        LinkState::Skipped { .. } => 7,
        LinkState::Offline => 8,
        LinkState::Finished => 9,
    }
}

/// What can be downloaded first: online, unknown, web page, offline, unsupported (the
/// order the Link Grabber's filter panel lists them in).
pub fn availability_rank(a: Availability) -> u8 {
    match a {
        Availability::Online => 0,
        Availability::Unknown => 1,
        Availability::WebPage => 2,
        Availability::Offline => 3,
        Availability::Unsupported => 4,
    }
}

/// Lowest first, as the engine ranks priorities.
fn priority_rank(p: Priority) -> u8 {
    p as u8
}

fn text(s: &str) -> SortKey {
    SortKey::Text(s.to_lowercase())
}

fn number(n: Option<impl Into<i128>>) -> SortKey {
    SortKey::Number(n.map(Into::into))
}

/// What `link` sorts by in `col`. `save_to` is its package's folder.
pub fn link_key(link: &LinkInfo, save_to: &str, col: Column) -> SortKey {
    match col {
        Column::Name => text(&link.name),
        Column::Size => number(link.size),
        Column::Host => text(&link.host),
        Column::Status => number(Some(status_rank(&link.state))),
        Column::Availability => number(Some(availability_rank(link.availability))),
        Column::Speed => number(Some(link.speed_bps)),
        Column::Eta => number(link.eta_secs),
        Column::Loaded => number(Some(link.bytes_loaded)),
        Column::Connections => number(Some(link.connections)),
        Column::Priority => number(Some(priority_rank(link.priority))),
        Column::SaveTo => text(save_to),
        Column::Added => number(Some(link.added_at)),
        Column::Finished => number(link.finished_at),
        Column::Comment => text(&link.comment),
    }
}

/// What a package sorts by: the roll-up the UI shows for it. Totals of sizes (unknown
/// if any size is), speeds, bytes and connections; its most active status; its longest
/// ETA; its first link's host; when its last link finished (unknown until all have).
pub fn package_key(p: &PackageInfo, links: &[&LinkInfo], col: Column) -> SortKey {
    let sum = |f: fn(&LinkInfo) -> u64| number(Some(links.iter().map(|l| f(l)).sum::<u64>()));
    match col {
        Column::Name => text(&p.name),
        Column::Size => number(
            links
                .iter()
                .map(|l| l.size.map(i128::from))
                .sum::<Option<i128>>(),
        ),
        Column::Host => text(links.first().map_or("", |l| l.host.as_str())),
        Column::Status => number(links.iter().map(|l| status_rank(&l.state)).min()),
        Column::Availability => number(
            links
                .iter()
                .map(|l| availability_rank(l.availability))
                .min(),
        ),
        Column::Speed => sum(|l| l.speed_bps),
        Column::Eta => number(links.iter().filter_map(|l| l.eta_secs).max()),
        Column::Loaded => sum(|l| l.bytes_loaded),
        Column::Connections => sum(|l| u64::from(l.connections)),
        Column::Priority => number(Some(priority_rank(p.priority))),
        Column::SaveTo => text(&p.save_to),
        Column::Added => number(Some(p.added_at)),
        Column::Finished => number(
            links
                .iter()
                .map(|l| l.finished_at)
                .collect::<Option<Vec<i64>>>()
                .and_then(|v| v.into_iter().max()),
        ),
        Column::Comment => text(&p.comment),
    }
}

/// Ascending order of two links of one package by `col`.
pub fn compare_links(a: &LinkInfo, b: &LinkInfo, col: Column) -> Ordering {
    link_key(a, "", col).compare(&link_key(b, "", col), true)
}

/// Ascending order of two packages (each with its links) by `col`.
pub fn compare_packages(
    a: (&PackageInfo, &[&LinkInfo]),
    b: (&PackageInfo, &[&LinkInfo]),
    col: Column,
) -> Ordering {
    package_key(a.0, a.1, col).compare(&package_key(b.0, b.1, col), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::rows::tests::{link, package};

    /// Sorts copies of `links` by `col` and returns their ids.
    fn order_of(links: &[LinkInfo], col: Column) -> Vec<u64> {
        let mut sorted: Vec<&LinkInfo> = links.iter().collect();
        sorted.sort_by(|a, b| compare_links(a, b, col));
        sorted.iter().map(|l| l.id.0).collect()
    }

    #[test]
    fn column_names_round_trip() {
        for col in Column::ALL {
            assert_eq!(Column::parse(col.name()), Some(col));
            let json = serde_json::to_string(&col).unwrap();
            assert_eq!(json, format!("\"{}\"", col.name()));
        }
        assert_eq!(Column::parse("colour"), None);
    }

    #[test]
    fn sort_by_each_column() {
        // Three links whose values differ in every column; 2 is smallest, then 3, then 1.
        let mut a = link(1, 1);
        let mut b = link(2, 1);
        let mut c = link(3, 1);
        a.name = "charlie.bin".into();
        b.name = "Alpha.bin".into();
        c.name = "bravo.bin".into();
        a.host = "c.example".into();
        b.host = "a.example".into();
        c.host = "B.example".into();
        a.size = Some(300);
        b.size = Some(100);
        c.size = Some(200);
        a.state = LinkState::Finished;
        b.state = LinkState::Downloading;
        c.state = LinkState::Queued;
        a.speed_bps = 30;
        b.speed_bps = 10;
        c.speed_bps = 20;
        a.eta_secs = Some(30);
        b.eta_secs = Some(10);
        c.eta_secs = Some(20);
        a.bytes_loaded = 3;
        b.bytes_loaded = 1;
        c.bytes_loaded = 2;
        a.connections = 3;
        b.connections = 1;
        c.connections = 2;
        a.priority = Priority::Highest;
        b.priority = Priority::Lowest;
        c.priority = Priority::Default;
        a.added_at = 30;
        b.added_at = 10;
        c.added_at = 20;
        a.finished_at = Some(30);
        b.finished_at = Some(10);
        c.finished_at = Some(20);
        a.comment = "z".into();
        b.comment = "a".into();
        c.comment = "m".into();
        a.availability = Availability::Offline;
        b.availability = Availability::Online;
        c.availability = Availability::Unknown;
        let links = [a, b, c];
        for col in Column::ALL {
            if col == Column::SaveTo {
                // Links of one package share the folder: no order among them.
                assert_eq!(order_of(&links, col), vec![1, 2, 3]);
                continue;
            }
            assert_eq!(order_of(&links, col), vec![2, 3, 1], "{col:?}");
        }

        // Unknown sizes sort last, ascending and descending.
        let mut unknown = links.clone();
        unknown[1].size = None;
        assert_eq!(order_of(&unknown, Column::Size), vec![3, 1, 2]);
        let key = |l: &LinkInfo| link_key(l, "", Column::Size);
        let mut desc: Vec<&LinkInfo> = unknown.iter().collect();
        desc.sort_by(|x, y| key(x).compare(&key(y), false));
        assert_eq!(
            desc.iter().map(|l| l.id.0).collect::<Vec<_>>(),
            vec![1, 3, 2]
        );
    }

    #[test]
    fn packages_sort_by_their_rollup() {
        let pa = package(1, &[11, 12]);
        let mut pb = package(2, &[21]);
        pb.name = "a package".into();
        let mut l11 = link(11, 1);
        let mut l12 = link(12, 1);
        let mut l21 = link(21, 2);
        l11.size = Some(100);
        l12.size = Some(100);
        l21.size = Some(150);
        l11.state = LinkState::Finished;
        l12.state = LinkState::Finished;
        l21.state = LinkState::Downloading;
        let a: Vec<&LinkInfo> = vec![&l11, &l12];
        let b: Vec<&LinkInfo> = vec![&l21];
        // Sizes are summed: 200 against 150.
        assert_eq!(
            compare_packages((&pa, &a), (&pb, &b), Column::Size),
            Ordering::Greater
        );
        // The most active link decides the status.
        assert_eq!(
            compare_packages((&pa, &a), (&pb, &b), Column::Status),
            Ordering::Greater
        );
        assert_eq!(
            compare_packages((&pa, &a), (&pb, &b), Column::Name),
            Ordering::Greater
        );
        // Finished: unknown until every link has finished.
        l11.finished_at = Some(5);
        l12.finished_at = None;
        let a: Vec<&LinkInfo> = vec![&l11, &l12];
        assert_eq!(
            package_key(&pa, &a, Column::Finished),
            SortKey::Number(None)
        );
        l12.finished_at = Some(9);
        let a: Vec<&LinkInfo> = vec![&l11, &l12];
        assert_eq!(
            package_key(&pa, &a, Column::Finished),
            SortKey::Number(Some(9))
        );
        // Availability: the package's most downloadable link.
        let mut l21 = link(21, 2);
        l21.availability = Availability::WebPage;
        let mut l22 = link(22, 2);
        l22.availability = Availability::Offline;
        assert_eq!(
            package_key(&pb, &[&l21, &l22], Column::Availability),
            SortKey::Number(Some(2))
        );
        // Save to is the package's own folder.
        assert_eq!(
            package_key(&pa, &a, Column::SaveTo),
            SortKey::Text("c:/dl/1".into())
        );
    }
}
