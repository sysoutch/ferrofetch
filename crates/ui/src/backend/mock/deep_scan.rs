//! The mock's "Scan deeper", following the engine's (`ferrofetch-core`'s
//! `queue/deep_scan.rs`): the page link shows the walk's progress while it reads one
//! page per step, each page adding a file link to the page's package; at the end the
//! page makes way for the files and one notice tells how it went. "Stop scanning" ends
//! it early: the files found stay, and so does the page.
//!
//! The mock has no network: a walk reads a fixed number of pages for its depth (more
//! with other sites allowed), and each page links to one file.

use ferrofetch_shared::links::DEEP_SCAN_MAX_DEPTH;
use ferrofetch_shared::{EngineEvent, LinkId, LinkState, Notice, ScanProgress};

use super::grabber::{found_file, CheckKind};
use super::model::{done, Model, Outcome};

/// Ticks (a quarter second each) the mock takes to read one page.
const PAGE_TICKS: u32 = 3;
/// Pages the mock finds per level of depth, and more when other sites may be read.
const PAGES_PER_LEVEL: u32 = 4;
const OTHER_SITE_PAGES: u32 = 2;
/// The fewest levels a deep scan follows, as the engine's.
const MIN_DEPTH: u8 = 1;
/// A page whose URL has this in it links to no files, as for a page scan.
const EMPTY_PAGE_MARKER: &str = "empty";

impl Model {
    /// Like the engine: a web page link of the Grabber is walked `depth` levels down.
    pub(super) fn scan_deeper(&mut self, id: LinkId, depth: u8, other_sites: bool) -> Outcome {
        if !self.grabber_page(id) {
            return done(Vec::new());
        }
        let depth = u32::from(depth.clamp(MIN_DEPTH, DEEP_SCAN_MAX_DEPTH));
        let pages = 1 + PAGES_PER_LEVEL * depth + if other_sites { OTHER_SITE_PAGES } else { 0 };
        self.begin_check(id, PAGE_TICKS, CheckKind::Deep);
        if let Some(l) = self.links.get_mut(&id) {
            l.state = LinkState::Checking;
            l.scan_progress = Some(ScanProgress {
                pages_waiting: pages,
                ..ScanProgress::default()
            });
        }
        done(vec![self.links_event(&[id])])
    }

    /// Like the engine: a running deep scan of `id` stops, keeping what it found.
    pub(super) fn cancel_scan(&mut self, id: LinkId) -> Outcome {
        let walking = self
            .checks
            .iter()
            .any(|c| c.link == id && c.kind == CheckKind::Deep);
        if !walking {
            return done(Vec::new());
        }
        self.checks.retain(|c| c.link != id);
        done(self.walk_ended(id, true))
    }

    /// One page of a deep scan read: its file joins the package, the progress moves on.
    pub(super) fn walk_page(&mut self, id: LinkId) -> Vec<EngineEvent> {
        let Some(link) = self.links.get(&id).cloned() else {
            return Vec::new();
        };
        let Some(mut progress) = link.scan_progress else {
            return Vec::new();
        };
        progress.pages_read += 1;
        progress.pages_waiting = progress.pages_waiting.saturating_sub(1);
        let mut found = Vec::new();
        if !link.url.to_ascii_lowercase().contains(EMPTY_PAGE_MARKER) {
            let file = found_file(&link, &format!("page-{}", progress.pages_read));
            found = self.take_in_found(&link, &[file]);
        }
        progress.files_found += found.len() as u32;
        if let Some(l) = self.links.get_mut(&id) {
            l.scan_progress = Some(progress);
        }
        found.push(id);
        let mut events = vec![
            self.links_event(&found),
            self.packages_event(&[link.package_id]),
        ];
        if progress.pages_waiting == 0 {
            events.extend(self.walk_ended(id, false));
        } else {
            self.begin_check(id, PAGE_TICKS, CheckKind::Deep);
        }
        events
    }

    /// The walk of `id` is over: having found files and not been stopped, the page
    /// makes way for them; one notice says how it went, in the engine's words.
    fn walk_ended(&mut self, id: LinkId, stopped: bool) -> Vec<EngineEvent> {
        let Some(link) = self.links.get_mut(&id) else {
            return Vec::new();
        };
        let progress = link.scan_progress.take().unwrap_or_default();
        link.state = LinkState::Queued;
        let url = link.url.clone();
        let read = counted(progress.pages_read, "page", "pages");
        let mut text = match progress.files_found {
            0 => format!("No file links were found on {url}: {read} read."),
            found => format!(
                "Deep scan of {url}: {read} read, {} found.",
                counted(found, "file link", "file links")
            ),
        };
        if stopped {
            text.push_str(" It was stopped before the end.");
        }
        let mut events = if progress.files_found > 0 && !stopped {
            self.drop_page(id)
        } else {
            vec![self.links_event(&[id])]
        };
        // Like the engine: finding nothing is the page scan's warning.
        events.push(EngineEvent::Notice(match progress.files_found {
            0 => Notice::Warning { text },
            _ => Notice::ScanFinished {
                text,
                complete: !stopped,
            },
        }));
        events
    }
}

fn counted(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
