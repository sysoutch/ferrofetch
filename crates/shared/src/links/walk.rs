//! The deep scan's walk: which links found on a page are files to collect and which are
//! pages to read next, and whether a page's redirect is followed. Pure, so the rules
//! (depth, same site, no local addresses from a public page, each page once, the page
//! and file budgets) are tested without a network; the engine runs the fetching around it.

use std::collections::HashSet;

use url::Url;

use super::{is_local_host, normalize_for_dedupe};

/// Most levels of pages below the given page a deep scan follows.
pub const DEEP_SCAN_MAX_DEPTH: u8 = 3;
/// The depth the dialog offers first: the given page and the pages it links to.
pub const DEEP_SCAN_DEFAULT_DEPTH: u8 = 1;
/// Most pages one deep scan reads, the given page included.
pub const DEEP_SCAN_MAX_PAGES: usize = 200;
/// Most file links one deep scan collects; each is checked over the network afterwards.
pub const DEEP_SCAN_MAX_FILES: usize = 5_000;
/// Most file links, and most other links, a deep scan takes from one page, in page
/// order; the rest of that page is ignored. A page of a few megabytes can hold a hundred
/// thousand links.
pub const DEEP_SCAN_MAX_PAGE_LINKS: usize = 2_000;
/// Most redirects followed for one page.
pub const DEEP_SCAN_MAX_REDIRECTS: u8 = 5;

/// What one deep scan may follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkRules {
    /// The given page's host: "the same site".
    host: String,
    /// Levels of pages below the given page that are read (the given page is level 0).
    depth: u8,
    /// Whether pages on other hosts are read too. Files are collected wherever they point.
    other_sites: bool,
    /// Most pages read, the given page included.
    max_pages: usize,
    /// Most file links collected.
    max_files: usize,
    /// The given page is itself on a local address (`is_local_host`): then so may be the
    /// pages it leads to. From a public page, no local address is ever read.
    local_allowed: bool,
}

impl WalkRules {
    /// The rules for a scan of `start`; a depth beyond `DEEP_SCAN_MAX_DEPTH` is taken as
    /// that, and a budget of zero as one.
    pub fn new(start: &Url, depth: u8, other_sites: bool, max_pages: usize, max_files: usize) -> WalkRules {
        let host = start.host_str().unwrap_or_default().to_string();
        WalkRules {
            local_allowed: is_local_host(&host),
            host,
            depth: depth.min(DEEP_SCAN_MAX_DEPTH),
            other_sites,
            max_pages: max_pages.max(1),
            max_files: max_files.max(1),
        }
    }

    pub fn max_pages(&self) -> usize {
        self.max_pages
    }

    pub fn max_files(&self) -> usize {
        self.max_files
    }

    /// What may be done with a page at `url`, whatever its level.
    fn judge(&self, url: &Url) -> Judged {
        let Some(host) = url.host_str().filter(|_| matches!(url.scheme(), "http" | "https")) else {
            return Judged::Ignore;
        };
        if !self.local_allowed && is_local_host(host) {
            return Judged::Skip;
        }
        if !self.other_sites && !same_host(host, &self.host) {
            return Judged::Skip;
        }
        Judged::Visit
    }
}

enum Judged {
    Visit,
    /// Not read under these rules (another site, a local address): counted as skipped.
    Skip,
    /// Not a web address at all.
    Ignore,
}

/// Whether two hosts, as written, are the same: letter case and a final dot aside.
pub fn same_host(a: &str, b: &str) -> bool {
    a.trim_end_matches('.').eq_ignore_ascii_case(b.trim_end_matches('.'))
}

/// The pages a scan has taken on (read or waiting to be) and skipped, and the files it
/// has collected, each by a key that does not tell spellings of one address apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalkSeen {
    pages: HashSet<String>,
    /// Pages taken on from links, the given page included: what the page budget counts.
    /// Redirect targets are in `pages` but not counted: the page they replace was.
    taken: usize,
    skipped: HashSet<String>,
    files: HashSet<String>,
}

impl WalkSeen {
    /// A scan that has taken on its given page and nothing else yet.
    pub fn starting_at(start: &Url) -> WalkSeen {
        WalkSeen { pages: HashSet::from([page_key(start)]), taken: 1, ..WalkSeen::default() }
    }

    /// Pages taken on so far, the given page included.
    pub fn pages(&self) -> usize {
        self.taken
    }

    /// Pages not read because the rules forbid them.
    pub fn skipped(&self) -> usize {
        self.skipped.len()
    }

    fn skip(&mut self, url: &Url) -> bool {
        self.skipped.insert(page_key(url))
    }
}

/// What to do with the links of one page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalkStep {
    /// New file links to collect, in page order.
    pub files: Vec<Url>,
    /// New pages to read next (one level further down), in page order.
    pub pages: Vec<Url>,
    /// A page that could have been followed was not: the page budget was used up.
    pub budget_hit: bool,
    /// A new file link was not collected: the file budget was used up.
    pub files_cut: bool,
    /// New pages not followed because the rules forbid them (another site, a local
    /// address), each counted once per scan.
    pub skipped: usize,
}

/// Splits the links found on a page of `level` (the given page is 0) into the files to
/// collect and the pages to read next. `files` and `pages` are the page's file links and
/// its other links, as the page reader told them apart. A file link is collected
/// wherever it points, once per scan, while the file budget lasts. A page is returned
/// at most once per scan (by `seen`), only while it is above the depth, on the same host
/// unless the rules allow others, never on a local address from a public start, and only
/// while the page budget lasts; links that are not `http(s)` are ignored.
pub fn walk_step(rules: &WalkRules, seen: &mut WalkSeen, level: u8, files: &[Url], pages: &[Url]) -> WalkStep {
    let mut step = WalkStep::default();
    for file in files.iter().filter(|u| matches!(u.scheme(), "http" | "https")) {
        let key = normalize_for_dedupe(file);
        if seen.files.contains(&key) {
            continue;
        }
        if seen.files.len() >= rules.max_files {
            step.files_cut = true;
            break;
        }
        seen.files.insert(key);
        step.files.push(file.clone());
    }
    if level >= rules.depth {
        return step;
    }
    for page in pages {
        match rules.judge(page) {
            Judged::Ignore => continue,
            Judged::Skip => {
                step.skipped += usize::from(seen.skip(page));
                continue;
            }
            Judged::Visit => {}
        }
        let key = page_key(page);
        if seen.pages.contains(&key) {
            continue;
        }
        if seen.taken >= rules.max_pages {
            step.budget_hit = true;
            break;
        }
        seen.pages.insert(key);
        seen.taken += 1;
        step.pages.push(page.clone());
    }
    step
}

/// What to do when a page answers with a redirect to `target`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectStep {
    /// Read `target` in its place.
    Follow,
    /// `target` is another page this scan has taken on already: nothing more to do.
    Known,
    /// The rules forbid `target` (another site, a local address): skipped, and counted.
    Skip,
    /// More than `DEEP_SCAN_MAX_REDIRECTS` redirects for one page: it cannot be read.
    TooFar,
    /// `target` is not an `http(s)` address: the page cannot be read.
    NotWeb,
}

/// Judges the `hops`-th redirect of the page `from` to `target`, as a link would be
/// judged: the same-site and local-address rules apply to where a page really is. A
/// redirect to another spelling of `from` itself (a slash added or dropped, a fragment)
/// is followed: it is how servers answer for folders. A redirect does not use the page
/// budget (the page it replaces did).
pub fn walk_redirect(rules: &WalkRules, seen: &mut WalkSeen, from: &Url, target: &Url, hops: u8) -> RedirectStep {
    if hops > DEEP_SCAN_MAX_REDIRECTS {
        return RedirectStep::TooFar;
    }
    match rules.judge(target) {
        Judged::Ignore => RedirectStep::NotWeb,
        Judged::Skip => {
            seen.skip(target);
            RedirectStep::Skip
        }
        Judged::Visit => taken_on(seen, from, target),
    }
}

/// `walk_redirect` for the given page itself: where it lands becomes the site of the
/// scan (a bare domain answering with its `www` host, say), unless the local-address
/// rule forbids it. Back to a page already taken on is a loop (`Known`).
pub fn walk_start_redirect(
    rules: &mut WalkRules,
    seen: &mut WalkSeen,
    from: &Url,
    target: &Url,
    hops: u8,
) -> RedirectStep {
    if hops > DEEP_SCAN_MAX_REDIRECTS {
        return RedirectStep::TooFar;
    }
    let Some(host) = target.host_str().filter(|_| matches!(target.scheme(), "http" | "https")) else {
        return RedirectStep::NotWeb;
    };
    if !rules.local_allowed && is_local_host(host) {
        seen.skip(target);
        return RedirectStep::Skip;
    }
    rules.host = host.to_string();
    taken_on(seen, from, target)
}

/// `Follow` for another spelling of `from` or a page not taken on yet (now taken on),
/// `Known` for another page already taken on.
fn taken_on(seen: &mut WalkSeen, from: &Url, target: &Url) -> RedirectStep {
    let key = page_key(target);
    if key == page_key(from) || seen.pages.insert(key) {
        RedirectStep::Follow
    } else {
        RedirectStep::Known
    }
}

/// One key for the spellings of one page: as for duplicates (host case, default port),
/// and also without any fragment (a place on the page, never sent to the server) or a
/// trailing slash on the path.
pub fn page_key(url: &Url) -> String {
    let mut page = url.clone();
    page.set_fragment(None);
    let mut key = normalize_for_dedupe(&page);
    // The path ends before the query; only a slash right there is dropped.
    let path_end = key.find('?').unwrap_or(key.len());
    if key[..path_end].ends_with('/') {
        key.remove(path_end - 1);
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "http://site.test/";

    fn u(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn urls(texts: &[&str]) -> Vec<Url> {
        texts.iter().map(|t| u(t)).collect()
    }

    fn strs(list: &[Url]) -> Vec<&str> {
        list.iter().map(Url::as_str).collect()
    }

    fn rules(depth: u8, other_sites: bool) -> WalkRules {
        WalkRules::new(&u(START), depth, other_sites, DEEP_SCAN_MAX_PAGES, DEEP_SCAN_MAX_FILES)
    }

    #[test]
    fn depth_zero_collects_files_and_follows_nothing() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&rules(0, false), &mut seen, 0, &urls(&["http://site.test/a.zip"]), &urls(&["http://site.test/b"]));
        assert_eq!(strs(&step.files), ["http://site.test/a.zip"]);
        assert!(step.pages.is_empty());
        assert!(!step.budget_hit, "the depth is the user's choice, not a limit");
    }

    #[test]
    fn depth_one_follows_the_given_page_links_only() {
        let r = rules(1, false);
        let mut seen = WalkSeen::starting_at(&u(START));
        let top = walk_step(&r, &mut seen, 0, &[], &urls(&["http://site.test/b", "http://site.test/c"]));
        assert_eq!(strs(&top.pages), ["http://site.test/b", "http://site.test/c"], "in page order");
        let below = walk_step(&r, &mut seen, 1, &urls(&["http://site.test/b.zip"]), &urls(&["http://site.test/d"]));
        assert_eq!(strs(&below.files), ["http://site.test/b.zip"], "files of level 1 are collected");
        assert!(below.pages.is_empty(), "level 2 is too deep");
    }

    #[test]
    fn depth_three_goes_three_levels_down() {
        let r = rules(3, false);
        let mut seen = WalkSeen::starting_at(&u(START));
        for level in 0..3u8 {
            let next = format!("http://site.test/l{}", level + 1);
            let step = walk_step(&r, &mut seen, level, &[], &urls(&[&next]));
            assert_eq!(strs(&step.pages), [next.as_str()], "level {level}");
        }
        let step = walk_step(&r, &mut seen, 3, &urls(&["http://site.test/deep.zip"]), &urls(&["http://site.test/l4"]));
        assert_eq!(strs(&step.files), ["http://site.test/deep.zip"]);
        assert!(step.pages.is_empty());
        // More than the most is the most.
        assert_eq!(WalkRules::new(&u(START), 9, false, 5, 5), WalkRules::new(&u(START), 3, false, 5, 5));
    }

    #[test]
    fn other_hosts_are_followed_only_when_allowed_but_files_always_count() {
        let files = urls(&["http://cdn.test/a.zip"]);
        let pages = urls(&["http://other.test/p", "http://site.test/q"]);
        let mut seen = WalkSeen::starting_at(&u(START));
        let same = walk_step(&rules(1, false), &mut seen, 0, &files, &pages);
        assert_eq!(strs(&same.files), ["http://cdn.test/a.zip"]);
        assert_eq!(strs(&same.pages), ["http://site.test/q"]);
        let mut seen = WalkSeen::starting_at(&u(START));
        let any = walk_step(&rules(1, true), &mut seen, 0, &files, &pages);
        assert_eq!(strs(&any.pages), ["http://other.test/p", "http://site.test/q"]);
    }

    #[test]
    fn a_host_differing_only_in_case_is_the_same_site() {
        // `Url` already lower-cases web hosts, so this shows the whole path only; the
        // comparison itself is tested on raw text in `hosts_are_compared_as_written_without_case`.
        let r = WalkRules::new(&u("http://Site.TEST/"), 1, false, 10, 10);
        let mut seen = WalkSeen::starting_at(&u("http://Site.TEST/"));
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://SITE.test/x", "http://site.test.evil/y"]));
        assert_eq!(strs(&step.pages), ["http://site.test/x"]);
    }

    #[test]
    fn a_page_linking_to_itself_and_cycles_return_each_page_once() {
        let r = rules(3, false);
        let mut seen = WalkSeen::starting_at(&u(START));
        let a = walk_step(&r, &mut seen, 0, &[], &urls(&[START, "http://site.test/b"]));
        assert_eq!(strs(&a.pages), ["http://site.test/b"], "the given page is not read again");
        let b = walk_step(&r, &mut seen, 1, &[], &urls(&[START, "http://site.test/b", "http://site.test/c"]));
        assert_eq!(strs(&b.pages), ["http://site.test/c"]);
        let c = walk_step(&r, &mut seen, 2, &[], &urls(&[START, "http://site.test/b", "http://site.test/c"]));
        assert!(c.pages.is_empty());
        assert_eq!(seen.pages(), 3);
    }

    #[test]
    fn the_same_page_twice_on_one_page_is_returned_once() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&rules(1, false), &mut seen, 0, &urls(&["http://site.test/a.zip", "http://site.test/a.zip#x"]), &urls(&["http://site.test/b", "http://site.test/b"]));
        assert_eq!(strs(&step.pages), ["http://site.test/b"]);
        assert_eq!(strs(&step.files), ["http://site.test/a.zip"]);
        // A file found again on a later page is not collected twice.
        let again = walk_step(&rules(1, false), &mut seen, 1, &urls(&["http://SITE.test:80/a.zip"]), &[]);
        assert!(again.files.is_empty());
    }

    #[test]
    fn fragments_and_trailing_slashes_do_not_make_two_pages() {
        let mut seen = WalkSeen::starting_at(&u("http://site.test/dir/"));
        let step = walk_step(
            &rules(1, false),
            &mut seen,
            0,
            &[],
            &urls(&["http://site.test/dir", "http://site.test/dir/#top", "http://site.test/other#a", "http://site.test/other/"]),
        );
        assert_eq!(strs(&step.pages), ["http://site.test/other#a"]);
        assert_eq!(page_key(&u("http://site.test/a/?q=1")), page_key(&u("http://site.test/a?q=1")));
        assert_ne!(page_key(&u("http://site.test/a?q=1")), page_key(&u("http://site.test/a?q=2")), "the query is part of the page");
        assert_ne!(page_key(&u("http://site.test/a?q=/")), page_key(&u("http://site.test/a?q=")), "a slash in the query stays");
    }

    #[test]
    fn non_http_links_are_ignored() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(
            &rules(1, true),
            &mut seen,
            0,
            &urls(&["ftp://site.test/a.zip", "https://site.test/b.zip"]),
            &urls(&["mailto:me@site.test", "ftp://site.test/dir/", "javascript:void(0)", "https://site.test/p"]),
        );
        assert_eq!(strs(&step.files), ["https://site.test/b.zip"]);
        assert_eq!(strs(&step.pages), ["https://site.test/p"]);
    }

    #[test]
    fn the_budget_stops_mid_page_and_says_so() {
        let r = WalkRules::new(&u(START), 2, false, 3, 10);
        let mut seen = WalkSeen::starting_at(&u(START));
        let pages = urls(&["http://site.test/1", "http://site.test/2", "http://site.test/3", "http://site.test/4"]);
        let step = walk_step(&r, &mut seen, 0, &urls(&["http://site.test/f.zip"]), &pages);
        assert_eq!(strs(&step.pages), ["http://site.test/1", "http://site.test/2"]);
        assert!(step.budget_hit);
        assert_eq!(strs(&step.files), ["http://site.test/f.zip"], "files of a page still count");
        // Once used up, no page comes back, and a page already taken on is no news.
        let later = walk_step(&r, &mut seen, 1, &[], &urls(&["http://site.test/1", "http://site.test/9"]));
        assert!(later.pages.is_empty());
        assert!(later.budget_hit);
        let known = walk_step(&r, &mut seen, 1, &[], &urls(&["http://site.test/2"]));
        assert!(!known.budget_hit);
        assert_eq!(seen.pages(), 3);
    }

    #[test]
    fn a_budget_exactly_used_is_not_a_cut() {
        let r = WalkRules::new(&u(START), 1, false, 2, 10);
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://site.test/1"]));
        assert_eq!(step.pages.len(), 1);
        assert!(!step.budget_hit);
        // At the depth, links are not followed whatever the budget: no cut either.
        let deeper = walk_step(&r, &mut seen, 1, &[], &urls(&["http://site.test/9"]));
        assert!(!deeper.budget_hit);
    }

    fn capped(max_pages: usize, max_files: usize) -> WalkRules {
        WalkRules::new(&u(START), 2, false, max_pages, max_files)
    }

    #[test]
    fn the_file_cap_stops_collecting_mid_page_and_says_so() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let files = urls(&["http://site.test/1.zip", "http://site.test/2.zip", "http://site.test/3.zip"]);
        let step = walk_step(&capped(10, 2), &mut seen, 0, &files, &[]);
        assert_eq!(strs(&step.files), ["http://site.test/1.zip", "http://site.test/2.zip"]);
        assert!(step.files_cut);
        // A file already collected is no news; any new one is cut again.
        let again = walk_step(&capped(10, 2), &mut seen, 1, &urls(&["http://site.test/1.zip"]), &[]);
        assert!(again.files.is_empty() && !again.files_cut);
        let more = walk_step(&capped(10, 2), &mut seen, 1, &urls(&["http://site.test/4.zip"]), &[]);
        assert!(more.files.is_empty() && more.files_cut);
    }

    #[test]
    fn the_real_caps_are_the_named_ones() {
        let r = WalkRules::new(&u(START), 1, false, DEEP_SCAN_MAX_PAGES, DEEP_SCAN_MAX_FILES);
        assert_eq!((r.max_pages(), r.max_files()), (200, 5_000));
        assert_eq!(DEEP_SCAN_MAX_PAGE_LINKS, 2_000);
    }

    #[test]
    fn hosts_are_compared_as_written_without_case() {
        assert!(same_host("Site.TEST", "site.test"));
        assert!(same_host("site.test.", "SITE.test"));
        assert!(!same_host("site.test", "site.test.evil"));
        assert!(!same_host("site.test", "sub.site.test"));
    }

    #[test]
    fn a_public_start_page_never_yields_a_local_page() {
        let local = urls(&[
            "http://127.0.0.1/admin", "http://localhost:8080/", "http://192.168.1.1/", "http://10.0.0.5/x",
            "http://[::1]/", "http://169.254.169.254/latest", "http://[fd00::1]/", "http://LOCALHOST./",
        ]);
        for other_sites in [false, true] {
            let r = WalkRules::new(&u(START), 3, other_sites, 100, 100);
            let mut seen = WalkSeen::starting_at(&u(START));
            let step = walk_step(&r, &mut seen, 0, &[], &local);
            assert!(step.pages.is_empty(), "{:?}", step.pages);
            assert_eq!(step.skipped, local.len(), "each counted as skipped");
            for target in &local {
                assert_eq!(walk_redirect(&r, &mut seen, &u("http://site.test/from"), target, 1), RedirectStep::Skip, "{target}");
            }
        }
        // File links are only collected, never fetched by the walk: they stay.
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&rules(1, true), &mut seen, 0, &urls(&["http://127.0.0.1/a.zip"]), &[]);
        assert_eq!(step.files.len(), 1);
    }

    #[test]
    fn a_local_start_page_may_read_local_pages() {
        let start = u("http://127.0.0.1:8080/");
        let r = WalkRules::new(&start, 1, true, 100, 100);
        let mut seen = WalkSeen::starting_at(&start);
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://localhost:9090/p", "http://127.0.0.1:8080/q"]));
        assert_eq!(strs(&step.pages), ["http://localhost:9090/p", "http://127.0.0.1:8080/q"]);
    }

    #[test]
    fn skipped_pages_are_counted_once_each() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let r = rules(2, false);
        let first = walk_step(&r, &mut seen, 0, &[], &urls(&["http://other.test/a", "http://other.test/a#x", "http://other.test/b"]));
        assert_eq!(first.skipped, 2);
        let again = walk_step(&r, &mut seen, 1, &[], &urls(&["http://other.test/b", "http://other.test/c"]));
        assert_eq!(again.skipped, 1);
        // Below the depth nothing is followed, so nothing is skipped either.
        let deep = walk_step(&r, &mut seen, 2, &[], &urls(&["http://other.test/d"]));
        assert_eq!(deep.skipped, 0);
    }

    #[test]
    fn redirects_are_judged_like_links() {
        let mut seen = WalkSeen::starting_at(&u(START));
        let r = rules(1, false);
        let from = u("http://site.test/from");
        assert_eq!(walk_redirect(&r, &mut seen, &from, &u("http://site.test/moved"), 1), RedirectStep::Follow);
        // The same target again (or the given page) is not read twice.
        assert_eq!(walk_redirect(&r, &mut seen, &from, &u("http://site.test/moved/"), 1), RedirectStep::Known);
        assert_eq!(walk_redirect(&r, &mut seen, &from, &u(START), 1), RedirectStep::Known);
        // Another site with the switch off: skipped, and counted once.
        assert_eq!(walk_redirect(&r, &mut seen, &from, &u("http://other.test/x"), 1), RedirectStep::Skip);
        assert_eq!(seen.skipped(), 1);
        assert_eq!(walk_redirect(&rules(1, true), &mut seen, &from, &u("http://other.test/x"), 1), RedirectStep::Follow);
        assert_eq!(walk_redirect(&r, &mut seen, &from, &u("ftp://site.test/f"), 1), RedirectStep::NotWeb);
        assert_eq!(
            walk_redirect(&r, &mut seen, &from, &u("http://site.test/far"), DEEP_SCAN_MAX_REDIRECTS + 1),
            RedirectStep::TooFar
        );
        // A redirect does not use the page budget: the page it replaces did.
        assert_eq!(seen.pages(), 1);
    }

    #[test]
    fn a_redirect_to_another_spelling_of_the_same_page_is_followed() {
        let r = rules(1, false);
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://site.test/dir", "http://site.test/other"]));
        assert_eq!(step.pages.len(), 2);
        for (from, to) in [
            ("http://site.test/dir", "http://site.test/dir/"),
            ("http://site.test/dir/", "http://site.test/dir"),
            ("http://site.test/dir", "http://site.test/dir#top"),
        ] {
            assert_eq!(walk_redirect(&r, &mut seen, &u(from), &u(to), 1), RedirectStep::Follow, "{from} -> {to}");
        }
        // Another page already taken on is still known; the hop cap still bounds a loop.
        assert_eq!(walk_redirect(&r, &mut seen, &u("http://site.test/dir"), &u("http://site.test/other"), 1), RedirectStep::Known);
        let far = DEEP_SCAN_MAX_REDIRECTS + 1;
        assert_eq!(walk_redirect(&r, &mut seen, &u("http://site.test/dir"), &u("http://site.test/dir/"), far), RedirectStep::TooFar);
    }

    #[test]
    fn the_given_page_redirecting_makes_its_landing_host_the_site() {
        let mut r = rules(1, false);
        let mut seen = WalkSeen::starting_at(&u(START));
        let landing = u("http://www.site.test/");
        assert_eq!(walk_start_redirect(&mut r, &mut seen, &u(START), &landing, 1), RedirectStep::Follow);
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://www.site.test/x", "http://site.test/y"]));
        assert_eq!(strs(&step.pages), ["http://www.site.test/x"], "only the landing host is the site now");
        assert_eq!(step.skipped, 1);
        // The given page redirecting to itself under another spelling is read.
        let mut r = rules(1, false);
        let mut seen = WalkSeen::starting_at(&u("http://site.test/dir"));
        assert_eq!(
            walk_start_redirect(&mut r, &mut seen, &u("http://site.test/dir"), &u("http://site.test/dir/"), 1),
            RedirectStep::Follow
        );
        // Back to a page already taken on: a loop.
        assert_eq!(
            walk_start_redirect(&mut r, &mut seen, &u("http://site.test/a"), &u("http://site.test/dir"), 2),
            RedirectStep::Known
        );
    }

    #[test]
    fn the_given_page_may_not_land_on_a_local_address_from_a_public_one() {
        let mut r = rules(1, true);
        let mut seen = WalkSeen::starting_at(&u(START));
        assert_eq!(walk_start_redirect(&mut r, &mut seen, &u(START), &u("http://127.0.0.1/"), 1), RedirectStep::Skip);
        assert_eq!(walk_start_redirect(&mut r, &mut seen, &u(START), &u("mailto:x@site.test"), 1), RedirectStep::NotWeb);
        let far = DEEP_SCAN_MAX_REDIRECTS + 1;
        assert_eq!(walk_start_redirect(&mut r, &mut seen, &u(START), &u("http://www.site.test/"), far), RedirectStep::TooFar);
        // A local start may land on another local address, and that becomes the site.
        let start = u("http://127.0.0.1:1/");
        let mut r = WalkRules::new(&start, 1, false, 10, 10);
        let mut seen = WalkSeen::starting_at(&start);
        assert_eq!(walk_start_redirect(&mut r, &mut seen, &start, &u("http://localhost:2/land"), 1), RedirectStep::Follow);
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://localhost:2/next", "http://127.0.0.1:1/back"]));
        assert_eq!(strs(&step.pages), ["http://localhost:2/next"]);
    }

}
