//! The Link Grabber's quick filters: the side panel's groups (hosts, file types,
//! availability), each entry with how many links it has and whether it is shown.
//! Unticking an entry hides its links; a package none of whose links pass is hidden.
//! The counts are over the whole list, not what the filters leave, so an unticked
//! entry still says what it hides. The filters combine with the toolbar search, and
//! like the search they decide what per-link actions act on.

use std::collections::{BTreeMap, BTreeSet};

use super::rows::package_matches;
use crate::{Availability, LinkId, LinkInfo, PackageInfo};

/// What kind of file a link is, from its name's last extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileType {
    Archive,
    Video,
    Audio,
    Image,
    Document,
    Executable,
    DiskImage,
    Other,
}

impl FileType {
    /// Every type, in the order the panel lists them.
    pub const ALL: [FileType; 8] = [
        FileType::Archive,
        FileType::Video,
        FileType::Audio,
        FileType::Image,
        FileType::Document,
        FileType::Executable,
        FileType::DiskImage,
        FileType::Other,
    ];
}

/// The availabilities in the order the panel lists them: what can be downloaded first.
pub const AVAILABILITY_ORDER: [Availability; 5] = [
    Availability::Online,
    Availability::Unknown,
    Availability::WebPage,
    Availability::Offline,
    Availability::Unsupported,
];

/// Extensions of each type (lower case). Archives also include the numbered parts of
/// split archives, which `file_type` recognises by shape (`.001`, `.r00`, `.z01`).
const ARCHIVE: &[&str] = &[
    "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "lz", "lzma", "cab",
    "arj", "lzh", "ace", "zipx", "sit",
];
const VIDEO: &[&str] = &[
    "mkv", "mp4", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "ts", "m2ts", "3gp",
    "ogv", "vob",
];
const AUDIO: &[&str] = &[
    "mp3", "flac", "wav", "aac", "ogg", "oga", "opus", "m4a", "wma", "aiff", "ape", "mka",
];
const IMAGE: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "svg", "heic", "avif", "ico", "psd",
    "raw", "cr2", "nef",
];
const DOCUMENT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "txt", "rtf", "md",
    "csv", "epub", "mobi", "djvu", "json", "xml",
];
const EXECUTABLE: &[&str] = &[
    "exe", "msi", "msix", "appx", "bat", "cmd", "com", "ps1", "apk", "appimage", "deb", "rpm",
    "jar", "sh", "run",
];
const DISK_IMAGE: &[&str] = &[
    "iso", "img", "dmg", "vhd", "vhdx", "vmdk", "qcow2", "nrg", "mdf",
];

/// Digits in the number of a split archive's part (`.001`), as the engine reads them.
const SPLIT_DIGITS: usize = 3;
/// Digits after the letter of an old-style volume (`.r00`, `.z01`).
const VOLUME_DIGITS: usize = 2;

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The type of a file named `name`, from its last extension. Parts of split archives
/// count as archives: `.part1.rar` (by its `.rar`), `.7z.001` and `.001` (exactly three
/// digits), `.r00` and `.z01` (a letter and two digits). Any other number (a version,
/// a year) is not an extension: the one before it counts. No extension: `Other`.
pub fn file_type(name: &str) -> FileType {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return FileType::Other;
    };
    // ".hidden" is a name, not an extension.
    if stem.is_empty() || ext.is_empty() {
        return FileType::Other;
    }
    let ext = ext.to_ascii_lowercase();
    if all_digits(&ext) {
        if ext.len() == SPLIT_DIGITS {
            return FileType::Archive;
        }
        return match stem.rsplit_once('.') {
            Some((inner, before)) if !inner.is_empty() && !all_digits(before) => {
                by_extension(&before.to_ascii_lowercase())
            }
            _ => FileType::Other,
        };
    }
    let volume =
        ext.len() == VOLUME_DIGITS + 1 && matches!(&ext[..1], "r" | "z") && all_digits(&ext[1..]);
    if volume {
        return FileType::Archive;
    }
    by_extension(&ext)
}

/// The type a lower-case extension stands for.
fn by_extension(ext: &str) -> FileType {
    let groups: [(&[&str], FileType); 7] = [
        (ARCHIVE, FileType::Archive),
        (VIDEO, FileType::Video),
        (AUDIO, FileType::Audio),
        (IMAGE, FileType::Image),
        (DOCUMENT, FileType::Document),
        (EXECUTABLE, FileType::Executable),
        (DISK_IMAGE, FileType::DiskImage),
    ];
    groups
        .into_iter()
        .find(|(list, _)| list.contains(&ext))
        .map_or(FileType::Other, |(_, kind)| kind)
}

/// The entries the user unticked. Empty: nothing is hidden.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterOff {
    pub hosts: BTreeSet<String>,
    pub types: BTreeSet<FileType>,
    /// Few values; a list keeps `Availability` free of an ordering it does not need.
    pub availability: Vec<Availability>,
}

impl FilterOff {
    /// Nothing is hidden.
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.types.is_empty() && self.availability.is_empty()
    }

    /// Ticks or unticks the host `host`.
    pub fn set_host(&mut self, host: &str, shown: bool) {
        if shown {
            self.hosts.remove(host);
        } else {
            self.hosts.insert(host.to_string());
        }
    }

    pub fn set_type(&mut self, kind: FileType, shown: bool) {
        if shown {
            self.types.remove(&kind);
        } else {
            self.types.insert(kind);
        }
    }

    pub fn set_availability(&mut self, availability: Availability, shown: bool) {
        self.availability.retain(|a| *a != availability);
        if !shown {
            self.availability.push(availability);
        }
    }
}

/// The panel's three groups: `(entry, how many links of the list have it, shown)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuickFilters {
    pub hosts: Vec<(String, usize, bool)>,
    pub types: Vec<(FileType, usize, bool)>,
    pub availability: Vec<(Availability, usize, bool)>,
}

/// The groups for `links` (the whole list).
/// Hosts by how many links they have, most first, then by name; types and
/// availability in their fixed order. Only entries some link has, and the unticked
/// ones (with 0 when their links have gone), so the panel always shows what it hides.
pub fn build_quick_filters(links: &[&LinkInfo], off: &FilterOff) -> QuickFilters {
    let mut hosts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut types: BTreeMap<FileType, usize> = BTreeMap::new();
    let mut availability = [0usize; AVAILABILITY_ORDER.len()];
    for link in links {
        *hosts.entry(link.host.as_str()).or_default() += 1;
        *types.entry(file_type(&link.name)).or_default() += 1;
        if let Some(i) = AVAILABILITY_ORDER
            .iter()
            .position(|a| *a == link.availability)
        {
            availability[i] += 1;
        }
    }
    for host in &off.hosts {
        hosts.entry(host.as_str()).or_default();
    }
    let mut hosts: Vec<(String, usize, bool)> = hosts
        .into_iter()
        .map(|(host, n)| (host.to_string(), n, !off.hosts.contains(host)))
        .collect();
    // Stable: equal counts keep the map's name order.
    hosts.sort_by_key(|h| std::cmp::Reverse(h.1));
    QuickFilters {
        hosts,
        types: FileType::ALL
            .into_iter()
            .filter_map(|kind| {
                let n = types.get(&kind).copied().unwrap_or(0);
                let shown = !off.types.contains(&kind);
                (n > 0 || !shown).then_some((kind, n, shown))
            })
            .collect(),
        availability: AVAILABILITY_ORDER
            .into_iter()
            .zip(availability)
            .filter_map(|(a, n)| {
                let shown = !off.availability.contains(&a);
                (n > 0 || !shown).then_some((a, n, shown))
            })
            .collect(),
    }
}

/// Whether `link` passes the filters (none of its entries is unticked).
pub fn passes(link: &LinkInfo, off: &FilterOff) -> bool {
    if off.is_empty() {
        return true;
    }
    !off.hosts.contains(&link.host)
        && !off.availability.contains(&link.availability)
        && !off.types.contains(&file_type(&link.name))
}

/// The links of `pkg` the table shows: those the search shows (all of them without a
/// search, or when the package's own name or comment matches; otherwise those whose
/// own text matches, `link_matches`) that also pass the filters (`passes`). `None`
/// when that is every link of the package, so a selected package is sent whole.
pub fn shown_links_filtered(
    pkg: &PackageInfo,
    needle: &str,
    link_matches: &dyn Fn(LinkId) -> bool,
    passes: &dyn Fn(LinkId) -> bool,
) -> Option<Vec<LinkId>> {
    let searched =
        |id: LinkId| needle.trim().is_empty() || package_matches(pkg, needle) || link_matches(id);
    let shown: Vec<LinkId> = pkg
        .links
        .iter()
        .copied()
        .filter(|id| searched(*id) && passes(*id))
        .collect();
    (shown.len() != pkg.links.len()).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::rows::tests::{link, package};

    #[test]
    fn file_types_by_extension() {
        use FileType::*;
        let cases = [
            ("holiday-photos.part1.rar", Archive),
            ("holiday-photos.part12.RAR", Archive),
            ("backup.7z.001", Archive),
            ("backup.7z.012", Archive),
            ("old-split.r00", Archive),
            ("old-split.r17", Archive),
            ("split.z01", Archive),
            ("data.tar.gz", Archive),
            ("data.csv.gz", Archive),
            ("bundle.zip", Archive),
            ("movie.mkv", Video),
            ("Clip.MP4", Video),
            ("song.flac", Audio),
            ("photo.jpeg", Image),
            ("manual.pdf", Document),
            ("notes.txt", Document),
            ("setup.exe", Executable),
            ("installer.msi", Executable),
            ("ubuntu.iso", DiskImage),
            ("disk.vhdx", DiskImage),
            ("README", Other),
            ("archive.", Other),
            (".hidden", Other),
            ("strange.xyz", Other),
            ("", Other),
            // A number is a split part only with exactly three digits; any other
            // number is a version or a year, and the extension before it counts.
            ("kernel-6.1", Other),
            ("v1.2", Other),
            ("report.2023", Other),
            ("report.pdf.2023", Document),
            ("setup.exe.12", Executable),
            ("movie.mkv.001", Archive),
            ("old.r1", Other),
            ("old.z1", Other),
        ];
        for (name, want) in cases {
            assert_eq!(file_type(name), want, "{name}");
        }
    }

    /// Four links: two on a.example (a video online, an archive offline), one on
    /// b.example (an archive, a web page) and one on c.example (no extension, unknown).
    fn sample() -> Vec<LinkInfo> {
        let mut l = vec![link(1, 1), link(2, 1), link(3, 2), link(4, 2)];
        l[0].host = "a.example".into();
        l[0].name = "talk.mkv".into();
        l[0].availability = Availability::Online;
        l[1].host = "a.example".into();
        l[1].name = "set.part1.rar".into();
        l[1].availability = Availability::Offline;
        l[2].host = "b.example".into();
        l[2].name = "page.zip".into();
        l[2].availability = Availability::WebPage;
        l[3].host = "c.example".into();
        l[3].name = "LICENSE".into();
        l[3].availability = Availability::Unknown;
        l
    }

    #[test]
    fn quick_filters_count_and_hide() {
        let links = sample();
        let refs: Vec<&LinkInfo> = links.iter().collect();
        let none = FilterOff::default();
        assert!(none.is_empty());
        let q = build_quick_filters(&refs, &none);
        // Hosts by count, then by name; types and availability in their fixed order.
        assert_eq!(
            q.hosts,
            vec![
                ("a.example".to_string(), 2, true),
                ("b.example".to_string(), 1, true),
                ("c.example".to_string(), 1, true),
            ]
        );
        assert_eq!(
            q.types,
            vec![
                (FileType::Archive, 2, true),
                (FileType::Video, 1, true),
                (FileType::Other, 1, true),
            ]
        );
        assert_eq!(
            q.availability,
            vec![
                (Availability::Online, 1, true),
                (Availability::Unknown, 1, true),
                (Availability::WebPage, 1, true),
                (Availability::Offline, 1, true),
            ]
        );
        assert!(links.iter().all(|l| passes(l, &none)));

        // Unticking hides those links; the counts stay those of the whole list.
        let mut off = FilterOff::default();
        off.set_host("a.example", false);
        assert!(!off.is_empty());
        let shown: Vec<u64> = links
            .iter()
            .filter(|l| passes(l, &off))
            .map(|l| l.id.0)
            .collect();
        assert_eq!(shown, vec![3, 4]);
        let q = build_quick_filters(&refs, &off);
        assert_eq!(q.hosts[0], ("a.example".to_string(), 2, false));
        assert_eq!(q.types[0], (FileType::Archive, 2, true));

        // The groups combine: a link must pass each of them.
        off.set_type(FileType::Other, false);
        off.set_availability(Availability::WebPage, false);
        assert!(links.iter().all(|l| !passes(l, &off)));
        let q = build_quick_filters(&refs, &off);
        assert_eq!(q.types[2], (FileType::Other, 1, false));
        assert_eq!(q.availability[2], (Availability::WebPage, 1, false));

        // Ticking again shows them again; ticking twice changes nothing.
        off.set_host("a.example", true);
        off.set_host("a.example", true);
        off.set_type(FileType::Other, true);
        off.set_availability(Availability::WebPage, true);
        off.set_availability(Availability::WebPage, true);
        assert_eq!(off, FilterOff::default());

        // An unticked entry whose links have all gone stays listed (with 0), so the
        // panel still says that something is hidden and it can be ticked again.
        let mut off = FilterOff::default();
        off.set_host("gone.example", false);
        off.set_availability(Availability::Unsupported, false);
        let q = build_quick_filters(&refs, &off);
        assert!(q.hosts.contains(&("gone.example".to_string(), 0, false)));
        assert!(q
            .availability
            .contains(&(Availability::Unsupported, 0, false)));

        // No links: nothing to list.
        assert_eq!(
            build_quick_filters(&[], &FilterOff::default()),
            QuickFilters::default()
        );
    }

    #[test]
    fn shown_links_combine_search_and_filters() {
        let links = sample();
        let pkg = package(1, &[1, 2]);
        let get = |id: LinkId| links.iter().find(|l| l.id == id).unwrap();
        let text = |needle: &'static str| {
            move |id: LinkId| crate::view::rows::link_matches(get(id), needle)
        };
        let mut off = FilterOff::default();
        let pass = |off: &FilterOff| {
            let off = off.clone();
            move |id: LinkId| passes(get(id), &off)
        };
        // Neither search nor filters: the whole package.
        assert_eq!(shown_links_filtered(&pkg, "", &text(""), &pass(&off)), None);
        // A filter alone narrows it.
        off.set_availability(Availability::Offline, false);
        assert_eq!(
            shown_links_filtered(&pkg, "", &text(""), &pass(&off)),
            Some(vec![LinkId(1)])
        );
        // A search alone narrows it.
        let none = FilterOff::default();
        assert_eq!(
            shown_links_filtered(&pkg, "set", &text("set"), &pass(&none)),
            Some(vec![LinkId(2)])
        );
        // Both: what passes both, possibly nothing.
        assert_eq!(
            shown_links_filtered(&pkg, "set", &text("set"), &pass(&off)),
            Some(vec![])
        );
        // The package's own name matching shows all its links to the search, and the
        // filters still apply.
        assert_eq!(
            shown_links_filtered(&pkg, "package 1", &text("package 1"), &pass(&off)),
            Some(vec![LinkId(1)])
        );
        assert_eq!(
            shown_links_filtered(&pkg, "package 1", &text("package 1"), &pass(&none)),
            None
        );
    }
}
