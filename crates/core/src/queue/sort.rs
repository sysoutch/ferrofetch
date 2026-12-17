//! Sort keys for the list columns, so a column sort in the UI can become the real order.

use ferrofetch_shared::view::sort::availability_rank;
use ferrofetch_shared::{LinkInfo, LinkState, PackageInfo};

use super::Model;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Column {
    Name,
    Size,
    Host,
    Status,
    /// The Link Grabber's check result, most downloadable first.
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
    /// The column names the UI sends; anything else is `None`.
    pub fn parse(name: &str) -> Option<Column> {
        Some(match name {
            "name" => Column::Name,
            "size" => Column::Size,
            "host" => Column::Host,
            "availability" => Column::Availability,
            "status" => Column::Status,
            "speed" => Column::Speed,
            "eta" => Column::Eta,
            "loaded" => Column::Loaded,
            "connections" => Column::Connections,
            "priority" => Column::Priority,
            "save_to" => Column::SaveTo,
            "added" => Column::Added,
            "finished" => Column::Finished,
            "comment" => Column::Comment,
            _ => return None,
        })
    }
}

/// A value to sort by. `Number(None)` is unknown (a size not learned yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Text(String),
    Number(Option<i128>),
}

/// Known values in the asked direction; unknown values always after them, so an
/// unknown size never pretends to be the smallest or the largest.
pub(crate) fn compare(a: &Key, b: &Key, ascending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let directed = |o: Ordering| if ascending { o } else { o.reverse() };
    match (a, b) {
        (Key::Text(a), Key::Text(b)) => directed(a.cmp(b)),
        (Key::Number(Some(a)), Key::Number(Some(b))) => directed(a.cmp(b)),
        (Key::Number(None), Key::Number(Some(_))) => Ordering::Greater,
        (Key::Number(Some(_)), Key::Number(None)) => Ordering::Less,
        _ => Ordering::Equal,
    }
}

fn text(s: &str) -> Key {
    Key::Text(s.to_lowercase())
}

fn number(n: Option<impl Into<i128>>) -> Key {
    Key::Number(n.map(Into::into))
}

/// Most active first, so an ascending status sort shows what is happening at the top.
fn status_rank(state: &LinkState) -> u8 {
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

fn priority_rank(p: ferrofetch_shared::Priority) -> u8 {
    p as u8
}

pub(crate) fn link_key(link: &LinkInfo, package: &PackageInfo, column: Column) -> Key {
    match column {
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
        Column::SaveTo => text(&package.save_to),
        Column::Added => number(Some(link.added_at)),
        Column::Finished => number(link.finished_at),
        Column::Comment => text(&link.comment),
    }
}

/// A package sorts by the roll-up the UI shows for it: totals of sizes, speeds and
/// bytes (unknown if any size is), its most active status, its longest ETA, and when
/// its last link finished (unknown until all have).
pub(crate) fn package_key(model: &Model, p: &PackageInfo, column: Column) -> Key {
    let links: Vec<&LinkInfo> = model.links_of(p.id).collect();
    let sum = |f: fn(&LinkInfo) -> u64| number(Some(links.iter().map(|l| f(l)).sum::<u64>()));
    let all = |f: fn(&LinkInfo) -> Option<i128>| -> Option<Vec<i128>> {
        links.iter().map(|l| f(l)).collect()
    };
    match column {
        Column::Name => text(&p.name),
        Column::Size => number(all(|l| l.size.map(i128::from)).map(|v| v.iter().sum::<i128>())),
        Column::Host => text(links.first().map_or("", |l| l.host.as_str())),
        Column::Status => number(links.iter().map(|l| status_rank(&l.state)).min()),
        Column::Availability => number(links.iter().map(|l| availability_rank(l.availability)).min()),
        Column::Speed => sum(|l| l.speed_bps),
        Column::Eta => number(links.iter().filter_map(|l| l.eta_secs).max()),
        Column::Loaded => sum(|l| l.bytes_loaded),
        Column::Connections => sum(|l| u64::from(l.connections)),
        Column::Priority => number(Some(priority_rank(p.priority))),
        Column::SaveTo => text(&p.save_to),
        Column::Added => number(Some(p.added_at)),
        Column::Finished => {
            number(all(|l| l.finished_at.map(i128::from)).and_then(|v| v.into_iter().max()))
        }
        Column::Comment => text(&p.comment),
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::*;

    #[test]
    fn unknown_sorts_last_either_way() {
        let (small, big, unknown) = (Key::Number(Some(1)), Key::Number(Some(2)), Key::Number(None));
        assert_eq!(compare(&small, &big, true), Ordering::Less);
        assert_eq!(compare(&small, &big, false), Ordering::Greater);
        assert_eq!(compare(&unknown, &small, true), Ordering::Greater);
        assert_eq!(compare(&unknown, &small, false), Ordering::Greater);
        assert_eq!(Column::parse("colour"), None);
        assert_eq!(Column::parse("save_to"), Some(Column::SaveTo));
    }

    #[test]
    fn availability_is_a_column() {
        assert_eq!(Column::parse("availability"), Some(Column::Availability));
        let mut link = ferrofetch_shared::LinkInfo {
            id: ferrofetch_shared::LinkId(1),
            package_id: ferrofetch_shared::PackageId(1),
            url: "https://a.example/x".into(),
            name: "x".into(),
            host: "a.example".into(),
            size: None,
            state: LinkState::Queued,
            availability: ferrofetch_shared::Availability::Offline,
            enabled: true,
            priority: Default::default(),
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
        };
        let package = PackageInfo {
            id: ferrofetch_shared::PackageId(1),
            list: ferrofetch_shared::ListKind::Grabber,
            name: "p".into(),
            save_to: "C:/dl".into(),
            comment: String::new(),
            priority: Default::default(),
            archive_password: None,
            auto_extract: false,
            extract_state: Default::default(),
            links: vec![link.id],
            added_at: 0,
            finish_announced: false,
            extracted: Vec::new(),
        };
        let offline = link_key(&link, &package, Column::Availability);
        link.availability = ferrofetch_shared::Availability::Online;
        let online = link_key(&link, &package, Column::Availability);
        assert_eq!(compare(&online, &offline, true), Ordering::Less);
    }
}
