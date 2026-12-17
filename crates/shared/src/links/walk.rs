//! The deep scan's walk: which links found on a page are files to collect and which are
//! pages to read next. Pure, so the rules (depth, same site, each page once, the page
//! budget) are tested without a network; the engine runs the fetching around it.

use std::collections::HashSet;

use url::Url;

use super::normalize_for_dedupe;

/// Most levels of pages below the given page a deep scan follows.
pub const DEEP_SCAN_MAX_DEPTH: u8 = 3;
/// The depth the dialog offers first: the given page and the pages it links to.
pub const DEEP_SCAN_DEFAULT_DEPTH: u8 = 1;
/// Most pages one deep scan reads, the given page included.
pub const DEEP_SCAN_MAX_PAGES: usize = 200;

/// What one deep scan may follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkRules {
    /// The given page's host, lower case: "the same site".
    host: String,
    /// Levels of pages below the given page that are read (the given page is level 0).
    depth: u8,
    /// Whether pages on other hosts are read too. Files are collected wherever they point.
    other_sites: bool,
    /// Most pages read, the given page included.
    max_pages: usize,
}

impl WalkRules {
    /// The rules for a scan of `start`; a depth beyond `DEEP_SCAN_MAX_DEPTH` is taken as
    /// that, and a budget of zero as one (the given page is always read).
    pub fn new(start: &Url, depth: u8, other_sites: bool, max_pages: usize) -> WalkRules {
        WalkRules {
            host: start.host_str().unwrap_or_default().to_ascii_lowercase(),
            depth: depth.min(DEEP_SCAN_MAX_DEPTH),
            other_sites,
            max_pages: max_pages.max(1),
        }
    }

    pub fn max_pages(&self) -> usize {
        self.max_pages
    }

    /// Whether a page on `url` may be read under these rules, whatever its level.
    fn may_visit(&self, url: &Url) -> bool {
        if !matches!(url.scheme(), "http" | "https") {
            return false;
        }
        self.other_sites || url.host_str().is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
    }
}

/// The pages a scan has taken on (read or waiting to be) and the files it has collected,
/// each by a key that does not tell spellings of one address apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalkSeen {
    pages: HashSet<String>,
    files: HashSet<String>,
}

impl WalkSeen {
    /// A scan that has taken on its given page and nothing else yet.
    pub fn starting_at(start: &Url) -> WalkSeen {
        WalkSeen { pages: HashSet::from([page_key(start)]), files: HashSet::new() }
    }

    /// Pages taken on so far, the given page included.
    pub fn pages(&self) -> usize {
        self.pages.len()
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
}

/// Splits the links found on a page of `level` (the given page is 0) into the files to
/// collect and the pages to read next. `files` and `pages` are the page's file links and
/// its other links, as the page reader told them apart. A page is returned at most once
/// per scan (by `seen`), only while it is above the depth, on the same host unless the
/// rules allow others, and only while the budget lasts; links that are not `http(s)`
/// are ignored. A file link is collected wherever it points, once per scan.
pub fn walk_step(rules: &WalkRules, seen: &mut WalkSeen, level: u8, files: &[Url], pages: &[Url]) -> WalkStep {
    let mut step = WalkStep::default();
    for file in files.iter().filter(|u| matches!(u.scheme(), "http" | "https")) {
        if seen.files.insert(normalize_for_dedupe(file)) {
            step.files.push(file.clone());
        }
    }
    if level >= rules.depth {
        return step;
    }
    for page in pages.iter().filter(|u| rules.may_visit(u)) {
        let key = page_key(page);
        if seen.pages.contains(&key) {
            continue;
        }
        if seen.pages.len() >= rules.max_pages {
            step.budget_hit = true;
            break;
        }
        seen.pages.insert(key);
        step.pages.push(page.clone());
    }
    step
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
        WalkRules::new(&u(START), depth, other_sites, DEEP_SCAN_MAX_PAGES)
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
        assert_eq!(WalkRules::new(&u(START), 9, false, 5), WalkRules::new(&u(START), 3, false, 5));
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
        let r = WalkRules::new(&u("http://Site.TEST/"), 1, false, 10);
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
        let r = WalkRules::new(&u(START), 2, false, 3);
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
        let r = WalkRules::new(&u(START), 1, false, 2);
        let mut seen = WalkSeen::starting_at(&u(START));
        let step = walk_step(&r, &mut seen, 0, &[], &urls(&["http://site.test/1"]));
        assert_eq!(step.pages.len(), 1);
        assert!(!step.budget_hit);
        // At the depth, links are not followed whatever the budget: no cut either.
        let deeper = walk_step(&r, &mut seen, 1, &[], &urls(&["http://site.test/9"]));
        assert!(!deeper.budget_hit);
    }
}
