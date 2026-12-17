//! The mock's Link Grabber, following the engine's rules (`ferrofetch-core`'s
//! `queue/grabber.rs`, `queue/confirm.rs`, `queue/scan.rs`): pasted links land in the
//! Grabber at once, checking (or unsupported, never checked), and their check results
//! arrive a few ticks later, one link at a time; `confirm` moves only links that can be
//! downloaded, splitting a partly movable package; a page scan replaces the page with
//! the files it links to, or says it found none.
//!
//! The mock has no network: what a check finds is decided by the URL (see
//! `check_result`), a scanned page always links to the same few files, and a video page
//! always holds the same video (`video_pages.rs`).

use std::collections::HashSet;

use ferrofetch_shared::links::{find_urls, has_media_part, normalize_for_dedupe};
use ferrofetch_shared::view::confirm_outcome::movable;
use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, LinkId, LinkInfo, LinkState, ListKind, Notice, PackageId,
    PackageInfo, Priority, Selection,
};

use super::fixtures;
use super::model::{done, now_secs, Model, Outcome};

/// Ticks (a quarter second each) the first check of a paste takes; each later link one
/// more, up to `CHECK_TICKS_SPREAD` more, so the results trickle in as the engine's do.
const CHECK_TICKS_MIN: u32 = 3;
const CHECK_TICKS_SPREAD: u32 = 8;
/// Ticks a page scan takes.
const SCAN_TICKS: u32 = 6;
/// How many file links a scanned page has in the mock.
const SCANNED_FILES: usize = 3;
/// What the engine says when the text has no link (its `NO_LINKS_FOUND`).
const NO_LINKS_FOUND: &str = "No links were found in the text.";
/// The engine's name for a package whose file names give none.
const DEFAULT_PACKAGE_NAME: &str = "Downloads";
/// A URL with one of these in it checks as offline.
const OFFLINE_MARKERS: &[&str] = &["offline", "dead", "gone", "404"];
/// A URL whose last segment has one of these extensions (or none) is a web page.
const PAGE_EXTENSIONS: &[&str] = &["html", "htm", "php", "asp", "aspx"];
/// A page whose URL has this in it links to no files when scanned.
const EMPTY_PAGE_MARKER: &str = "empty";
/// Schemes the mock's plugins handle; anything else (ftp) is unsupported.
const SUPPORTED_SCHEMES: &[&str] = &["http", "https"];
/// Sizes a check reports lie between these, decided by the URL.
const MIN_CHECKED_SIZE: u64 = 1024 * 1024;
const CHECKED_SIZE_SPAN: u64 = 2 * 1024 * 1024 * 1024;
/// Hosts and extensions of `big_paste`'s links (one host's links check offline).
const BIG_PASTE_HOSTS: &[&str] = &["one.example.com", "two.example.net", "dead.example.org"];
const BIG_PASTE_EXTENSIONS: &[&str] = &["zip", "mkv", "pdf", "html", "iso"];
/// The engine names a second file of the same name in a package `name (2).ext`.
const FIRST_COPY_NUMBER: u32 = 2;

/// What a pending check does when it is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    /// Finds whether the file is there and its size.
    Check,
    /// Reads a web page for the files it links to (asked for by the user).
    Scan,
    /// Expands a video page into the parts the video settings choose.
    Video,
    /// Reads the next page of a deep scan (`deep_scan.rs`).
    Deep,
}

/// A check or page scan under way.
#[derive(Clone, Debug)]
pub struct PendingCheck {
    pub link: LinkId,
    pub ticks_left: u32,
    pub kind: CheckKind,
}

/// The address of a file the mock finds on the page of `page`, told apart by `tag`.
pub(super) fn found_file(page: &LinkInfo, tag: &str) -> String {
    let base = page.url.trim_end_matches('/');
    let stem = package_name_for(&page.name).replace(' ', "-");
    format!("{base}/{stem}-{tag}.zip")
}

/// What the mock's check finds for `url`.
fn check_result(url: &str) -> (Availability, Option<u64>) {
    let lower = url.to_ascii_lowercase();
    if OFFLINE_MARKERS.iter().any(|m| lower.contains(m)) {
        return (Availability::Offline, None);
    }
    // A part of a video (its address is the video page's): a file, never a page.
    let is_part = has_media_part(url);
    let last = lower
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let is_page = !is_part
        && match last.rsplit_once('.') {
            Some((_, ext)) => PAGE_EXTENSIONS.contains(&ext),
            None => true,
        };
    if is_page {
        return (Availability::WebPage, None);
    }
    // FNV-1a: a stable size per URL.
    let hash = lower.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    (
        Availability::Online,
        Some(MIN_CHECKED_SIZE + hash % CHECKED_SIZE_SPAN),
    )
}

/// The engine's automatic package name: the file name without its extension (and
/// without the volume of a split archive), dots and underscores read as spaces.
pub(super) fn package_name_for(file: &str) -> String {
    let lower = file.to_ascii_lowercase();
    let mut stem = file;
    if let Some(at) = lower.find(".part").filter(|_| lower.ends_with(".rar")) {
        stem = &file[..at];
    } else if let Some((s, _)) = stem.rsplit_once('.') {
        stem = s;
        // `.7z.001`: the archive's own extension goes too.
        if let Some((inner, ext)) = stem.rsplit_once('.') {
            if ["7z", "zip", "rar"].contains(&ext.to_ascii_lowercase().as_str()) {
                stem = inner;
            }
        }
    }
    let words: Vec<&str> = stem
        .split(['.', '_'])
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        DEFAULT_PACKAGE_NAME.to_string()
    } else {
        words.join(" ")
    }
}

/// The last path segment of `url` (its host when there is none), as a file name.
fn name_from_url(url: &str, host: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let after_host = path.split("://").nth(1).unwrap_or(path);
    match after_host.split_once('/') {
        Some((_, rest)) => rest
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or(host)
            .to_string(),
        None => host.to_string(),
    }
}

/// `name`, or `name (2).ext`, `name (3).ext`… whichever `taken` does not report.
pub(super) fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (FIRST_COPY_NUMBER..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_string())
}

impl Model {
    fn in_grabber(&self, id: LinkId) -> bool {
        self.links
            .get(&id)
            .and_then(|l| self.package_index(l.package_id))
            .is_some_and(|i| self.packages[i].list == ListKind::Grabber)
    }

    /// The links of every package of `list`, in display order.
    fn links_in_list(&self, list: ListKind) -> Vec<LinkId> {
        self.packages
            .iter()
            .filter(|p| p.list == list)
            .flat_map(|p| p.links.iter().copied())
            .collect()
    }

    /// Normalised keys of every link in either list (the engine's `known_links`).
    fn known_links(&self) -> HashSet<String> {
        self.links
            .values()
            .filter_map(|l| find_urls(&l.url).into_iter().next())
            .map(|u| normalize_for_dedupe(&u))
            .collect()
    }

    /// The Grabber package of this name (letter case ignored) and folder, if any.
    pub(super) fn grabber_package(&self, name: &str, save_to: &str) -> Option<PackageId> {
        self.packages
            .iter()
            .find(|p| {
                p.list == ListKind::Grabber
                    && p.save_to == save_to
                    && p.name.eq_ignore_ascii_case(name)
            })
            .map(|p| p.id)
    }

    /// Starts (or restarts) a check or scan of `link`.
    pub(super) fn begin_check(&mut self, link: LinkId, ticks: u32, kind: CheckKind) {
        self.checks.retain(|c| c.link != link);
        self.checks.push(PendingCheck {
            link,
            ticks_left: ticks,
            kind,
        });
    }

    /// How a check of `url` goes: like the engine, a video page is expanded wherever a
    /// check starts (a paste, the start, "check again").
    fn check_kind(&self, url: &str) -> CheckKind {
        if self.is_video_page(url) {
            CheckKind::Video
        } else {
            CheckKind::Check
        }
    }

    /// At start, like the engine's `recheck_unknown`: a Grabber link shown as checking
    /// is checked, not left checking for ever.
    pub fn resume_checks(&mut self) {
        let checking: Vec<LinkId> = self
            .links_in_list(ListKind::Grabber)
            .into_iter()
            .filter(|id| {
                self.links
                    .get(id)
                    .is_some_and(|l| l.state == LinkState::Checking)
            })
            .collect();
        for (i, id) in checking.into_iter().enumerate() {
            let kind = self
                .links
                .get(&id)
                .map_or(CheckKind::Check, |l| self.check_kind(&l.url));
            self.begin_check(id, CHECK_TICKS_MIN + i as u32 % CHECK_TICKS_SPREAD, kind);
        }
    }

    /// Like the engine: the links found in the text that neither list has yet go into
    /// the Grabber at once, checking (or unsupported), grouped into packages by name
    /// and folder; text without any link is refused.
    pub(super) fn add_links(&mut self, req: AddLinksRequest) -> Outcome {
        let urls = find_urls(&req.text);
        if urls.is_empty() {
            return Err(NO_LINKS_FOUND.into());
        }
        let mut known = self.known_links();
        let fresh: Vec<_> = urls
            .into_iter()
            .filter(|u| known.insert(normalize_for_dedupe(u)))
            .collect();
        if fresh.is_empty() {
            return done(Vec::new());
        }
        let save_to = req
            .save_to
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.settings.general.download_dir.clone());
        let chosen_name = req
            .package_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        let now = now_secs();
        let mut ids = Vec::new();
        let mut touched: Vec<PackageId> = Vec::new();
        let mut new_package = false;
        for (i, url) in fresh.into_iter().enumerate() {
            let id = LinkId(self.new_id());
            let host = url.host_str().unwrap_or_default().to_string();
            let supported = SUPPORTED_SCHEMES.contains(&url.scheme());
            let name = name_from_url(url.as_str(), &host);
            let package_name = chosen_name
                .clone()
                .unwrap_or_else(|| package_name_for(&name));
            let package = match self.grabber_package(&package_name, &save_to) {
                Some(p) => p,
                None => {
                    let p = PackageId(self.new_id());
                    let mut info =
                        fixtures::package(p, ListKind::Grabber, &package_name, Vec::new(), now);
                    info.save_to = save_to.clone();
                    info.priority = req.priority;
                    info.archive_password = req.archive_password.clone();
                    info.auto_extract =
                        req.auto_extract.unwrap_or(self.settings.extraction.enabled);
                    self.packages.push(info);
                    new_package = true;
                    p
                }
            };
            let (state, availability) = if supported {
                (LinkState::Checking, Availability::Unknown)
            } else {
                (LinkState::Queued, Availability::Unsupported)
            };
            let taken = |n: &str| {
                self.links
                    .values()
                    .any(|l| l.package_id == package && l.name.eq_ignore_ascii_case(n))
            };
            let name = unique_name(&name, taken);
            let mut link =
                fixtures::link(id, package, &host, &name, None, state, availability, now);
            link.url = url.to_string();
            link.resumable = None;
            // A chosen priority goes to the links; the default leaves theirs.
            if req.priority != Priority::Default {
                link.priority = req.priority;
            }
            self.links.insert(id, link);
            if let Some(i) = self.package_index(package) {
                self.packages[i].links.push(id);
            }
            if !touched.contains(&package) {
                touched.push(package);
            }
            if supported {
                let kind = self.check_kind(url.as_str());
                self.begin_check(id, CHECK_TICKS_MIN + i as u32 % CHECK_TICKS_SPREAD, kind);
            }
            ids.push(id);
        }
        if req.auto_start {
            self.auto_start.push(ids.clone());
        }
        let mut events = vec![self.packages_event(&touched), self.links_event(&ids)];
        if new_package {
            events.push(self.order_event(ListKind::Grabber));
        }
        // Unsupported links are checked already; a paste of only those starts now.
        events.extend(self.settle_auto_start());
        done(events)
    }

    /// Like the engine: the selected Grabber links (a selected package: all its links;
    /// nothing selected: the whole Grabber) that can be downloaded move to Downloads.
    pub(super) fn confirm(&mut self, sel: Selection) -> Outcome {
        let links = if sel.packages.is_empty() && sel.links.is_empty() {
            self.links_in_list(ListKind::Grabber)
        } else {
            self.expand(&sel)
        };
        let mut events = self.move_to_downloads(&links);
        events.extend(self.fill_slots());
        done(events)
    }

    /// Package by package, in Grabber order: the movable links join the Downloads
    /// package of the same name and folder, or their whole package moves, or a copy of
    /// it is made for them. What stays keeps its package.
    fn move_to_downloads(&mut self, links: &[LinkId]) -> Vec<EngineEvent> {
        let moving: HashSet<LinkId> = links
            .iter()
            .copied()
            .filter(|id| self.in_grabber(*id) && self.links.get(id).is_some_and(movable))
            .collect();
        if moving.is_empty() {
            return Vec::new();
        }
        let order: Vec<PackageId> = self
            .packages
            .iter()
            .filter(|p| p.list == ListKind::Grabber)
            .map(|p| p.id)
            .collect();
        let mut touched: Vec<PackageId> = Vec::new();
        let mut moved: Vec<LinkId> = Vec::new();
        let mut dropped: Vec<PackageId> = Vec::new();
        for from in order {
            let Some(at) = self.package_index(from) else {
                continue;
            };
            let source = self.packages[at].clone();
            let going: Vec<LinkId> = source
                .links
                .iter()
                .copied()
                .filter(|l| moving.contains(l))
                .collect();
            if going.is_empty() {
                continue;
            }
            let whole = going.len() == source.links.len();
            let existing = self
                .packages
                .iter()
                .find(|p| {
                    p.list == ListKind::Downloads
                        && p.save_to == source.save_to
                        && p.name.eq_ignore_ascii_case(&source.name)
                })
                .map(|p| p.id);
            let target = match existing {
                Some(target) => target,
                None if whole => {
                    // The package itself goes, to the end of Downloads.
                    let mut package = self.packages.remove(at);
                    package.list = ListKind::Downloads;
                    self.packages.push(package);
                    touched.push(from);
                    moved.extend(going);
                    continue;
                }
                None => {
                    let id = PackageId(self.new_id());
                    self.packages.push(PackageInfo {
                        id,
                        list: ListKind::Downloads,
                        links: Vec::new(),
                        added_at: now_secs(),
                        ..source.clone()
                    });
                    id
                }
            };
            for link in &going {
                let name = self
                    .links
                    .get(link)
                    .map(|l| l.name.clone())
                    .unwrap_or_default();
                let taken = |n: &str| {
                    self.links
                        .values()
                        .any(|l| l.package_id == target && l.name.eq_ignore_ascii_case(n))
                };
                let name = unique_name(&name, taken);
                if let Some(l) = self.links.get_mut(link) {
                    l.package_id = target;
                    l.name = name;
                }
            }
            if let Some(i) = self.package_index(target) {
                self.packages[i].links.extend(going.iter().copied());
            }
            if let Some(i) = self.package_index(from) {
                self.packages[i].links.retain(|l| !moving.contains(l));
                if self.packages[i].links.is_empty() {
                    self.packages.remove(i);
                    dropped.push(from);
                } else {
                    touched.push(from);
                }
            }
            touched.push(target);
            moved.extend(going);
        }
        touched.retain(|p| !dropped.contains(p));
        touched.dedup();
        let mut events = vec![self.packages_event(&touched), self.links_event(&moved)];
        if !dropped.is_empty() {
            events.push(EngineEvent::Removed {
                packages: dropped,
                links: Vec::new(),
            });
        }
        events.push(self.order_event(ListKind::Grabber));
        events.push(self.order_event(ListKind::Downloads));
        events
    }

    /// A paste of `count` new links on a few hosts with mixed results, for the debug
    /// trigger `bigPaste`.
    pub fn big_paste(&mut self, count: usize) -> Vec<EngineEvent> {
        let batch = self.next_id;
        let text: Vec<String> = (0..count)
            .map(|i| {
                let host = BIG_PASTE_HOSTS[i % BIG_PASTE_HOSTS.len()];
                let ext = BIG_PASTE_EXTENSIONS[i % BIG_PASTE_EXTENSIONS.len()];
                format!("https://{host}/batch{batch}/file-{i}.{ext}")
            })
            .collect();
        let request = AddLinksRequest {
            text: text.join("\n"),
            save_to: None,
            package_name: Some(format!("Big paste {batch}")),
            archive_password: None,
            priority: Priority::Default,
            auto_extract: None,
            auto_start: false,
        };
        self.add_links(request).map(|(_, e)| e).unwrap_or_default()
    }

    /// Like the engine: the selected Grabber links are checked again from scratch.
    pub(super) fn recheck(&mut self, sel: Selection) -> Outcome {
        let ids: Vec<LinkId> = self
            .expand(&sel)
            .into_iter()
            .filter(|id| self.in_grabber(*id))
            .collect();
        for (i, id) in ids.iter().enumerate() {
            let supported = self.links.get(id).is_some_and(|l| {
                SUPPORTED_SCHEMES
                    .iter()
                    .any(|s| l.url.starts_with(&format!("{s}://")))
            });
            if supported {
                if let Some(l) = self.links.get_mut(id) {
                    // A deep scan of it, if one ran, is replaced by the check.
                    l.scan_progress = None;
                    if matches!(l.state, LinkState::Queued | LinkState::Checking) {
                        l.state = LinkState::Checking;
                    }
                }
                let kind = self
                    .links
                    .get(id)
                    .map_or(CheckKind::Check, |l| self.check_kind(&l.url));
                self.begin_check(*id, CHECK_TICKS_MIN + i as u32 % CHECK_TICKS_SPREAD, kind);
            } else {
                self.checks.retain(|c| c.link != *id);
                if let Some(l) = self.links.get_mut(id) {
                    l.availability = Availability::Unsupported;
                    if l.state == LinkState::Checking {
                        l.state = LinkState::Queued;
                    }
                }
            }
        }
        done(vec![self.links_event(&ids)])
    }

    /// A Grabber link the check found to be a web page, if `id` is one.
    pub(super) fn grabber_page(&self, id: LinkId) -> bool {
        self.in_grabber(id)
            && self
                .links
                .get(&id)
                .is_some_and(|l| l.availability == Availability::WebPage)
    }

    /// Like the engine: a web page link is read for the files it links to.
    pub(super) fn scan_page(&mut self, id: LinkId) -> Outcome {
        if !self.grabber_page(id) {
            return done(Vec::new());
        }
        self.begin_check(id, SCAN_TICKS, CheckKind::Scan);
        if let Some(l) = self.links.get_mut(&id) {
            l.state = LinkState::Checking;
            // A deep scan of it, if one ran, is replaced.
            l.scan_progress = None;
        }
        done(vec![self.links_event(&[id])])
    }

    /// Like the engine: a web page link is taken as the file to download.
    pub(super) fn download_anyway(&mut self, id: LinkId) -> Outcome {
        if !self.grabber_page(id) {
            return done(Vec::new());
        }
        self.checks.retain(|c| c.link != id);
        if let Some(l) = self.links.get_mut(&id) {
            l.availability = Availability::Online;
            l.scan_progress = None;
            if l.state == LinkState::Checking {
                l.state = LinkState::Queued;
            }
        }
        let mut events = vec![self.links_event(&[id])];
        if self.settings.grabber.auto_add {
            events.extend(self.move_to_downloads(&[id]));
        }
        done(events)
    }

    /// One tick of the checks: those due report, like the engine's `on_checked` and
    /// `on_scanned`; then auto add and auto start, as the engine does after a check.
    pub fn tick_checks(&mut self) -> Vec<EngineEvent> {
        for check in &mut self.checks {
            check.ticks_left = check.ticks_left.saturating_sub(1);
        }
        let (due, waiting): (Vec<PendingCheck>, Vec<PendingCheck>) =
            self.checks.drain(..).partition(|c| c.ticks_left == 0);
        self.checks = waiting;
        if due.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut checked = Vec::new();
        // Parts of expanded video pages: they arrive checked, so auto add takes them too.
        let mut parts = Vec::new();
        for check in due {
            match check.kind {
                CheckKind::Scan => {
                    events.extend(self.scanned(check.link));
                    continue;
                }
                CheckKind::Video => {
                    let (expanded, found) = self.expand_video_page(check.link);
                    events.extend(expanded);
                    parts.extend(found);
                    continue;
                }
                CheckKind::Deep => {
                    events.extend(self.walk_page(check.link));
                    continue;
                }
                CheckKind::Check => {}
            }
            let Some(link) = self.links.get_mut(&check.link) else {
                continue;
            };
            let (availability, size) = check_result(&link.url);
            link.availability = availability;
            link.size = size;
            if link.state == LinkState::Checking {
                link.state = LinkState::Queued;
            }
            checked.push(check.link);
        }
        if !checked.is_empty() {
            events.push(self.links_event(&checked));
        }
        if self.settings.grabber.auto_add {
            checked.extend(parts);
            events.extend(self.move_to_downloads(&checked));
        }
        events.extend(self.settle_auto_start());
        events
    }

    /// A page scan has ended: the page's files replace it in its package, or, finding
    /// none, the page stays and a warning says so.
    fn scanned(&mut self, page: LinkId) -> Vec<EngineEvent> {
        let Some(link) = self.links.get(&page).cloned() else {
            return Vec::new();
        };
        if link.url.to_ascii_lowercase().contains(EMPTY_PAGE_MARKER) {
            if let Some(l) = self.links.get_mut(&page) {
                l.state = LinkState::Queued;
            }
            return vec![
                self.links_event(&[page]),
                EngineEvent::Notice(Notice::Warning {
                    text: format!("No file links were found on {}.", link.url),
                }),
            ];
        }
        let text: Vec<String> = (1..=SCANNED_FILES)
            .map(|n| found_file(&link, &format!("file-{n}")))
            .collect();
        let found = self.take_in_found(&link, &text);
        let mut events = vec![self.links_event(&found)];
        events.extend(self.drop_page(page));
        events
    }

    /// File links found on a page of the Grabber link `page`, put into its package as
    /// checking (those already in a list dropped), their checks started, as the engine
    /// takes in a scan's results. Returns the new links.
    pub(super) fn take_in_found(&mut self, page: &LinkInfo, urls: &[String]) -> Vec<LinkId> {
        let mut known = self.known_links();
        let now = now_secs();
        let mut found = Vec::new();
        for url in find_urls(&urls.join("\n")) {
            if !known.insert(normalize_for_dedupe(&url)) {
                continue;
            }
            let id = LinkId(self.new_id());
            let host = url.host_str().unwrap_or_default().to_string();
            let name = name_from_url(url.as_str(), &host);
            let mut new = fixtures::link(
                id,
                page.package_id,
                &host,
                &name,
                None,
                LinkState::Checking,
                Availability::Unknown,
                now,
            );
            new.url = url.to_string();
            new.resumable = None;
            self.links.insert(id, new);
            if let Some(i) = self.package_index(page.package_id) {
                self.packages[i].links.push(id);
            }
            let kind = self.check_kind(url.as_str());
            self.begin_check(
                id,
                CHECK_TICKS_MIN + found.len() as u32 % CHECK_TICKS_SPREAD,
                kind,
            );
            found.push(id);
        }
        found
    }

    /// The page link goes, replaced by the files found on it; its package stays (it
    /// holds the files now).
    pub(super) fn drop_page(&mut self, page: LinkId) -> Vec<EngineEvent> {
        let Some(link) = self.links.remove(&page) else {
            return Vec::new();
        };
        if let Some(i) = self.package_index(link.package_id) {
            self.packages[i].links.retain(|l| *l != page);
        }
        vec![
            EngineEvent::Removed {
                packages: Vec::new(),
                links: vec![page],
            },
            self.packages_event(&[link.package_id]),
        ]
    }

    /// Pastes added with "start at once" whose links are all checked: what can be
    /// downloaded goes to Downloads and the downloads start.
    fn settle_auto_start(&mut self) -> Vec<EngineEvent> {
        let still_checking =
            |m: &Model, ids: &[LinkId]| ids.iter().any(|id| m.checks.iter().any(|c| c.link == *id));
        let (ready, waiting): (Vec<Vec<LinkId>>, Vec<Vec<LinkId>>) =
            std::mem::take(&mut self.auto_start)
                .into_iter()
                .partition(|ids| !still_checking(self, ids));
        self.auto_start = waiting;
        let mut events = Vec::new();
        for ids in ready {
            events.extend(self.move_to_downloads(&ids));
            // The engine's start: queued again what was stopped by hand, then run.
            events.extend(self.start());
        }
        events
    }
}
