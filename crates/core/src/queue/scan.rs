//! Grabber actions on single links: reading a web page for the files it links to (that
//! page only; `deep_scan` follows its links further), replacing a page its plugin
//! expands (a video page) by the links it holds, taking a page as a file after all, and
//! checking links again (also at startup, for links whose check the last shutdown cut off).

use ferrofetch_shared::{Availability, EngineEvent, LinkId, LinkInfo, LinkState, ListKind, Notice, Selection};
use url::Url;

use super::actor::Actor;
use super::grabber::Intake;
use super::grouper::Grouper;
use crate::links::strip_url_credentials;
use crate::packaging::Overrides;
use crate::plugins::Crawled;
use crate::transfer::sanitize_file_name;

impl Actor {
    /// For a Grabber link the check found to be a web page: its plugin reads the page off
    /// the engine task; see `on_scanned`.
    pub(super) fn scan_page(&mut self, id: LinkId) {
        let Some(url) = self.grabber_page(id) else { return };
        let gen = self.grabber.begin(id, None);
        // A deep scan of it, if one ran, is replaced.
        self.clear_scan_progress(id);
        self.set_state(id, LinkState::Checking);
        self.spawn_scan(id, gen, url);
    }

    /// The page link is replaced by the file links found on it, added to its package the
    /// way pasted links are (duplicates dropped, then checked and filtered). With none
    /// found, or the page unreadable, it stays and the user is told why.
    pub(super) fn on_scanned(&mut self, id: LinkId, gen: u64, found: Result<Vec<Url>, String>) {
        let Some(paste) = self.grabber.take_report(id, gen) else { return };
        if let Some(paste) = paste {
            self.grabber.finish_one(paste);
        }
        let Some(link) = self.model.link(id).cloned() else { return self.after_grabber_change(Vec::new()) };
        let in_grabber = self.model.package(link.package_id).is_some_and(|p| p.list == ListKind::Grabber);
        let warning = match found {
            Ok(urls) if !urls.is_empty() && in_grabber => {
                let intake = self.page_intake(&link, link.url.clone());
                self.take_in(urls, intake);
                let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
                self.drop_grabber_link(id, &mut grouper);
                self.settle_leavers(&mut grouper);
                None
            }
            // The page is named without a login typed into its link.
            Ok(urls) if urls.is_empty() => {
                Some(format!("No file links were found on {}.", strip_url_credentials(&link.url)))
            }
            Ok(_) => None,
            Err(e) => Some(format!("{} could not be read: {e}", strip_url_credentials(&link.url))),
        };
        if self.model.link(id).is_some_and(|l| l.state == LinkState::Checking) {
            self.set_state(id, LinkState::Queued);
        }
        if let Some(text) = warning {
            self.emit(EngineEvent::Notice(Notice::Warning { text }));
        }
        self.after_grabber_change(Vec::new());
    }

    /// How file links found on a page scanned for `link` are taken in: into the page
    /// link's package, with `source` (the page they were found on) as their source. The
    /// package by name and folder too, so links whose checks a shutdown cuts off still go
    /// there at the next start.
    pub(super) fn page_intake(&self, link: &LinkInfo, source: String) -> Intake {
        let home = self.model.package(link.package_id);
        let overrides = Overrides {
            package_name: home.map(|p| p.name.clone()),
            save_to: home.map(|p| p.save_to.clone()),
            ..Overrides::default()
        };
        Intake::new(overrides, Some(source), Some(link.package_id))
    }

    /// A page added to the Grabber that its plugin expands (see `start_checks`) is
    /// replaced by the links found on it, taken in as a paste with the page's paste's
    /// choices: the user's folder, package name, priority and auto start hold, and the
    /// package is named after the page only when the user named none. With none found,
    /// or the page unreadable, the page stays as a web page and the user is told why.
    pub(super) fn on_expanded(&mut self, id: LinkId, gen: u64, found: Result<Crawled, String>) {
        let Some(paste) = self.grabber.take_report(id, gen) else { return };
        // Read before the paste's count is closed: a paste with nothing left to check
        // is forgotten at the end of this change.
        let pasted = self.grabber.intake(paste).map(|i| i.overrides.clone());
        if let Some(paste) = paste {
            self.grabber.finish_one(paste);
        }
        let Some(link) = self.model.link(id).cloned() else { return self.after_grabber_change(Vec::new()) };
        let home = self.model.package(link.package_id);
        let in_grabber = home.is_some_and(|p| p.list == ListKind::Grabber);
        // Crawled again by "check again", long after its paste: the folder of the page's
        // package holds instead (the user may have set it), as for a scanned page. Its
        // name does not: it was taken from the page's address, not given by the user.
        let fallback = || Overrides { save_to: home.map(|p| p.save_to.clone()), ..Overrides::default() };
        let mut overrides = pasted.unwrap_or_else(fallback);
        let warning = match found {
            Ok(crawled) if !crawled.links.is_empty() && in_grabber => {
                if overrides.package_name.is_none() {
                    // A plugin is outside code: the name it gives is made safe like a
                    // file name before it names a package (and its folder).
                    overrides.package_name =
                        crawled.package_name.as_deref().map(sanitize_file_name).filter(|n| !n.trim().is_empty());
                }
                self.take_in(crawled.links, Intake::new(overrides, Some(link.url.clone()), None));
                let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
                self.drop_grabber_link(id, &mut grouper);
                self.settle_leavers(&mut grouper);
                return self.after_grabber_change(Vec::new());
            }
            // Worded for videos: the video plugin is the only one that expands pages.
            Ok(crawled) if crawled.links.is_empty() => Some(format!("No videos were found on {}.", link.url)),
            // Moved out of the Grabber meanwhile: nothing replaces it there.
            Ok(_) => None,
            Err(e) => Some(format!("{} could not be read: {e}", link.url)),
        };
        self.keep_page(id);
        if let Some(text) = warning {
            // Neither the page nor the plugin's reason names a login typed into a link.
            self.emit(EngineEvent::Notice(Notice::Warning { text: strip_url_credentials(&text) }));
        }
        self.after_grabber_change(Vec::new());
    }

    /// A web page link is taken as the file to download: it can be confirmed now.
    pub(super) fn download_anyway(&mut self, id: LinkId) {
        if self.grabber_page(id).is_none() {
            return;
        }
        // A scan of it still running has nothing left to replace.
        self.grabber.cancel(id);
        self.clear_scan_progress(id);
        if let Some(link) = self.model.link_mut(id) {
            link.availability = Availability::Online;
            if link.state == LinkState::Checking {
                link.state = LinkState::Queued;
            }
        }
        self.touch_link(id);
        let auto_add = if self.settings.grabber.auto_add { vec![id] } else { Vec::new() };
        self.after_grabber_change(auto_add);
    }

    /// The selected Grabber links are checked again from scratch.
    pub(super) fn recheck(&mut self, sel: Selection) {
        let ids: Vec<LinkId> = self
            .model
            .expand(&sel)
            .into_iter()
            .filter(|id| self.in_grabber(*id))
            .collect();
        self.check_again(ids);
        self.after_grabber_change(Vec::new());
    }

    /// At startup: pastes a shutdown cut off are finished as they would have been
    /// (`resume_pastes`), and any other Grabber link of unknown availability (its check
    /// could not tell, or a recheck was cut off) is checked again, not left unchecked.
    pub(super) fn recheck_unknown(&mut self) {
        self.resume_pastes();
        let ids: Vec<LinkId> = self
            .model
            .links_in(ListKind::Grabber)
            // A finished or failed file moved into the Grabber has been downloaded; it
            // is not checked behind the user's back.
            .filter(|l| {
                l.pending_intake.is_none() && l.availability == Availability::Unknown && l.state == LinkState::Queued
            })
            .map(|l| l.id)
            .collect();
        self.check_again(ids);
        self.after_grabber_change(Vec::new());
        self.publish();
    }

    fn check_again(&mut self, ids: Vec<LinkId>) {
        let mut checks = Vec::new();
        for id in ids {
            // A deep scan of it, if one ran, is replaced by the check.
            self.clear_scan_progress(id);
            let Some(link) = self.model.link_mut(id) else { continue };
            let url = Url::parse(&link.url).ok().filter(|u| self.registry.find(u).is_some());
            match url {
                Some(url) => {
                    // Only a link waiting in the Grabber shows the check; one that
                    // already ran (moved here from Downloads) keeps its state.
                    if matches!(link.state, LinkState::Queued | LinkState::Checking) {
                        link.state = LinkState::Checking;
                    }
                    let gen = self.grabber.begin(id, None);
                    checks.push((id, gen, url));
                }
                None => {
                    // Never checked over the network: nothing can download it.
                    link.availability = Availability::Unsupported;
                    if link.state == LinkState::Checking {
                        link.state = LinkState::Queued;
                    }
                    self.grabber.cancel(id);
                }
            }
            self.touch_link(id);
        }
        self.start_checks(checks);
    }

    pub(super) fn in_grabber(&self, id: LinkId) -> bool {
        self.model
            .link(id)
            .and_then(|l| self.model.package(l.package_id))
            .is_some_and(|p| p.list == ListKind::Grabber)
    }

    /// The URL of `id` if it is a Grabber link found to be a web page.
    pub(super) fn grabber_page(&self, id: LinkId) -> Option<Url> {
        let link = self.model.link(id).filter(|l| l.availability == Availability::WebPage)?;
        if !self.in_grabber(id) {
            return None;
        }
        Url::parse(&link.url).ok()
    }
}
