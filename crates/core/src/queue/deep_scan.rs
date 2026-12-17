//! "Scan deeper" on the engine task: a Grabber web page link is read with the pages it
//! links to, a few levels down (`deep_walk` does the reading), and the file links found
//! join its package as a page scan's do, each with the page it was found on as its
//! source. The link shows the walk's progress while it runs; one notice tells how it went.

use ferrofetch_shared::links::{WalkRules, DEEP_SCAN_MAX_DEPTH, DEEP_SCAN_MAX_PAGES};
use ferrofetch_shared::{EngineEvent, LinkId, LinkState, ListKind, Notice, ScanProgress};
use url::Url;

use super::actor::Actor;
use super::deep_walk::{Walk, WalkStop, WalkSummary};
use super::grouper::Grouper;
use crate::links::strip_url_credentials;

/// The fewest levels a deep scan follows: with none it would be a page scan.
const MIN_DEPTH: u8 = 1;

impl Actor {
    /// For a Grabber link the check found to be a web page: walks it `depth` levels down
    /// (1 to `DEEP_SCAN_MAX_DEPTH`), on its own host only unless `other_sites`.
    pub(super) fn scan_deeper(&mut self, id: LinkId, depth: u8, other_sites: bool) {
        let Some(start) = self.grabber_page(id) else { return };
        let depth = depth.clamp(MIN_DEPTH, DEEP_SCAN_MAX_DEPTH);
        let rules = WalkRules::new(&start, depth, other_sites, page_budget(&start));
        let (gen, stop) = self.grabber.begin_walk(id);
        if let Some(link) = self.model.link_mut(id) {
            link.state = LinkState::Checking;
            link.scan_progress = Some(ScanProgress { pages_waiting: 1, ..ScanProgress::default() });
        }
        self.touch_link(id);
        self.spawn_walk(Walk { link: id, gen, start, rules, stop });
    }

    /// Stops the deep scan of `id`, if one runs. It still reports (`on_deep_scanned`):
    /// what it found so far stays.
    pub(super) fn cancel_scan(&mut self, id: LinkId) {
        self.grabber.stop_walk(id);
    }

    /// A page of a running deep scan was read: its new file links are taken in like a
    /// scanned page's, with that page as their source.
    pub(super) fn on_deep_page(&mut self, id: LinkId, gen: u64, page: Url, files: Vec<Url>, progress: ScanProgress) {
        if !self.grabber.is_current(id, gen) {
            return;
        }
        let Some(link) = self.model.link(id).cloned() else { return };
        if !files.is_empty() && self.in_grabber(id) {
            let intake = self.page_intake(&link, page.to_string());
            self.take_in(files, intake);
        }
        if let Some(l) = self.model.link_mut(id) {
            l.scan_progress = Some(progress);
        }
        self.show_link(id);
        self.after_grabber_change(Vec::new());
    }

    /// A deep scan has ended. Having found files and not been stopped, the page link is
    /// replaced by them, as after a page scan; otherwise it stays for another try. One
    /// notice says how it went.
    pub(super) fn on_deep_scanned(&mut self, id: LinkId, gen: u64, result: Result<WalkSummary, String>) {
        let Some(paste) = self.grabber.take_report(id, gen) else { return };
        if let Some(paste) = paste {
            self.grabber.finish_one(paste);
        }
        self.clear_scan_progress(id);
        let Some(link) = self.model.link(id).cloned() else { return self.after_grabber_change(Vec::new()) };
        // The page is named without a login typed into its link.
        let page = strip_url_credentials(&link.url);
        let notice = match result {
            Ok(summary) => {
                let replaced = summary.files_found > 0 && summary.stop != Some(WalkStop::Cancelled);
                if replaced && self.in_grabber(id) {
                    let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
                    self.drop_grabber_link(id, &mut grouper);
                    self.settle_leavers(&mut grouper);
                }
                let complete = summary.stop.is_none() && summary.failed_pages == 0;
                Notice::ScanFinished { text: describe(&page, &summary), complete }
            }
            Err(e) => Notice::Warning { text: format!("{page} could not be read: {e}") },
        };
        if self.model.link(id).is_some_and(|l| l.state == LinkState::Checking) {
            self.set_state(id, LinkState::Queued);
        }
        self.emit(EngineEvent::Notice(notice));
        self.after_grabber_change(Vec::new());
    }

    /// The link no longer shows a deep scan's progress (it ended, or other work replaced it).
    pub(super) fn clear_scan_progress(&mut self, id: LinkId) {
        if let Some(link) = self.model.link_mut(id) {
            if link.scan_progress.take().is_some() {
                self.touch_link(id);
            }
        }
    }
}

/// Most pages a scan of `start` reads: `DEEP_SCAN_MAX_PAGES`, or a test's own budget.
fn page_budget(start: &Url) -> usize {
    #[cfg(feature = "test-util")]
    if let Some(pages) = crate::transfer::fault::page_budget(start) {
        return pages;
    }
    let _ = start;
    DEEP_SCAN_MAX_PAGES
}

/// The notice's words: what was read and found, and what cut the scan short.
fn describe(page: &str, s: &WalkSummary) -> String {
    let mut text = format!(
        "Deep scan of {page}: {} read, {} found.",
        counted(s.pages_read, "page", "pages"),
        counted(s.files_found, "file link", "file links"),
    );
    match s.stop {
        Some(WalkStop::PageBudget(pages)) => {
            text.push_str(&format!(" It stopped at the limit of {pages} pages per scan; some pages were not read."))
        }
        Some(WalkStop::Cancelled) => text.push_str(" It was stopped before the end."),
        None => {}
    }
    if s.failed_pages > 0 {
        text.push_str(&format!(" {} could not be read.", counted(s.failed_pages, "page", "pages")));
    }
    text
}

fn counted(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_says_what_was_read_and_what_stopped_it() {
        let done = WalkSummary { pages_read: 1, files_found: 3, ..WalkSummary::default() };
        assert_eq!(describe("http://h/", &done), "Deep scan of http://h/: 1 page read, 3 file links found.");
        let cut = WalkSummary { pages_read: 200, files_found: 1, failed_pages: 2, stop: Some(WalkStop::PageBudget(200)) };
        let text = describe("http://h/", &cut);
        assert!(text.contains("200 pages read, 1 file link found"), "{text}");
        assert!(text.contains("limit of 200 pages"), "{text}");
        assert!(text.ends_with("2 pages could not be read."), "{text}");
        let stopped = WalkSummary { stop: Some(WalkStop::Cancelled), ..done };
        assert!(describe("http://h/", &stopped).contains("stopped before the end"));
    }
}
