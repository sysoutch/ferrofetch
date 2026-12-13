//! Editing the lists: adding, confirming, priorities, moving, sorting, merging, splitting
//! and patching packages and links. Run-state actions live in `control.rs`.

use ferrofetch_shared::{
    AddLinksRequest, Availability, ExtractState, LinkId, LinkInfo, LinkPatch, LinkState, ListKind,
    MoveTarget, PackageId, PackageInfo, PackagePatch, Priority, Selection,
};
use url::Url;

use super::actor::{unix_now, Actor};
use crate::constants::DEFAULT_PACKAGE_NAME;
use crate::error::EngineError;
use crate::transfer::file_name_from_response;

impl Actor {
    /// Temporary intake until the link grabber exists (Task 9 replaces this function):
    /// every http or https URL in `req.text`, one per line, goes straight to the end of
    /// the Downloads list as one package.
    pub(super) fn add_links_direct(&mut self, req: AddLinksRequest) -> Result<(), EngineError> {
        let urls: Vec<Url> = req
            .text
            .lines()
            .filter_map(|line| Url::parse(line.trim()).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .collect();
        if urls.is_empty() {
            return Err(EngineError("No http or https links found.".into()));
        }
        let package_id = self.model.new_package_id();
        let now = unix_now();
        let mut ids = Vec::new();
        for url in urls {
            let id = self.model.new_link_id();
            ids.push(id);
            self.model.insert_link(new_link(id, package_id, &url, now));
            self.touch_link(id);
        }
        let settings = &self.settings;
        let package = PackageInfo {
            id: package_id,
            list: ListKind::Downloads,
            name: req
                .package_name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_PACKAGE_NAME.to_string()),
            save_to: req
                .save_to
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| settings.general.download_dir.clone()),
            comment: String::new(),
            priority: req.priority,
            archive_password: req.archive_password,
            auto_extract: req.auto_extract.unwrap_or(settings.extraction.enabled),
            extract_state: ExtractState::Idle,
            links: ids,
            added_at: now,
        };
        let end = self.model.list(ListKind::Downloads).len();
        self.model.insert_package(package, end);
        self.touch_package(package_id);
        self.touch_list(ListKind::Downloads);
        if req.auto_start {
            self.start();
        } else {
            self.schedule();
        }
        Ok(())
    }

    /// Moves the selected Grabber packages (all of them for an empty selection) to the
    /// end of the Downloads list, keeping their order.
    pub(super) fn confirm(&mut self, _sel: Selection) {}

    /// Packages in the selection get the package priority, links the link priority.
    pub(super) fn set_priority(&mut self, sel: Selection, priority: Priority) {
        for id in self.model.selected_packages(&sel.packages) {
            if let Some(p) = self.model.package_mut(id) {
                p.priority = priority;
                self.touch_package(id);
            }
        }
        for id in self.model.selected_links(&sel.links) {
            if let Some(l) = self.model.link_mut(id) {
                l.priority = priority;
                self.touch_link(id);
            }
        }
    }

    pub(super) fn move_items(&mut self, _sel: Selection, _to: MoveTarget) {}

    pub(super) fn sort_list(&mut self, _list: ListKind, _column: &str, _ascending: bool) {}

    pub(super) fn update_package(&mut self, _patch: PackagePatch) {}

    pub(super) fn update_link(&mut self, _patch: LinkPatch) {}

    pub(super) fn merge_packages(&mut self, _sel: Selection, _name: String) {}

    pub(super) fn split_to_new_package(&mut self, _links: Vec<LinkId>, _name: String) {}

    /// Takes a package and whatever links it still has out of the lists.
    pub(super) fn drop_package(&mut self, id: PackageId) {
        if let Some((_, links)) = self.model.remove_package(id) {
            for l in links {
                self.forget_link(l.id);
            }
            self.forget_package(id);
        }
    }
}

fn new_link(id: LinkId, package_id: PackageId, url: &Url, now: i64) -> LinkInfo {
    LinkInfo {
        id,
        package_id,
        url: url.to_string(),
        name: file_name_from_response(url, None),
        host: url.host_str().unwrap_or_default().to_ascii_lowercase(),
        size: None,
        state: LinkState::Queued,
        availability: Availability::Unknown,
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: now,
        finished_at: None,
        comment: String::new(),
    }
}
