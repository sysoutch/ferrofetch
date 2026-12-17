//! The link grabber on the engine task: pasted links land in the Grabber list at once
//! (checking, or unsupported), are checked off the engine task, then filtered, run
//! through the packagizer and grouped into packages, and wait there to be confirmed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ferrofetch_shared::{
    AddLinksRequest, Availability, EngineEvent, ExtractState, LinkId, LinkInfo, LinkState, ListKind,
    Notice, PackageId, PackageInfo, Priority, Settings,
};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::actor::{unix_now, Actor};
use super::confirm::Arrival;
use super::grouper::{insert_in_order, Grouper};
use crate::constants::NO_LINKS_FOUND;
use crate::error::EngineError;
use crate::links::{find_urls, normalize_for_dedupe, Checker};
use crate::packaging::{is_filtered, link_host, place, LocalDate, Overrides, Placement};
use crate::plugins::CheckResult;
use crate::transfer::{file_name_from_response, sanitize_file_name};

/// One paste (or one page scan) whose links are still being checked.
#[derive(Clone)]
pub(super) struct Intake {
    pub overrides: Overrides,
    /// The page the links were found on; `None`: each link is its own source.
    pub source: Option<String>,
    /// The package the links go into (a scanned page's); `None`: grouped by name.
    pub home: Option<PackageId>,
}

impl Intake {
    pub fn new(overrides: Overrides, source: Option<String>, home: Option<PackageId>) -> Intake {
        Intake { overrides, source, home }
    }
}

struct OpenIntake {
    intake: Intake,
    /// Links of it whose check has not reported yet.
    pending: usize,
    /// Packages for which the user was already told that this paste's archive password
    /// was not taken (see `Actor::apply_paste_choices`): once per paste, not per link.
    told_password_kept: HashSet<PackageId>,
}

/// A check or page scan running for a link.
struct Pending {
    gen: u64,
    intake: Option<u64>,
    /// Stops a deep scan's walk (`None` for any other work): cancelled whenever the
    /// work ends or is replaced, so no walk outlives the scan it belongs to.
    stop: Option<CancellationToken>,
}

impl Pending {
    fn ended(self) -> Option<u64> {
        if let Some(stop) = self.stop {
            stop.cancel();
        }
        self.intake
    }
}

/// The grabber's part of the engine task's state.
pub(super) struct GrabberState {
    pub checker: Arc<Checker>,
    pending: HashMap<LinkId, Pending>,
    intakes: HashMap<u64, OpenIntake>,
    /// (paste, package) to confirm and start (auto start) as soon as no link of that
    /// paste in that package is still being checked, whatever the paste's other
    /// packages are doing.
    auto_start: Vec<(u64, PackageId)>,
    /// The package each new link was first put in. Its check then regroups it only if
    /// it is still there: a link the user moved meanwhile stays where they put it.
    placed: HashMap<LinkId, PackageId>,
    /// The paste each link of this session came from, so auto add can keep a paste's
    /// links together and in order in Downloads.
    pub paste_of: HashMap<LinkId, u64>,
    /// Warnings gathered during a grabber change, sent when it ends
    /// (`after_grabber_change`).
    notes: Vec<String>,
    next_gen: u64,
}

impl GrabberState {
    pub fn new(settings: &Settings) -> GrabberState {
        GrabberState {
            checker: Arc::new(checker_for(settings)),
            pending: HashMap::new(),
            intakes: HashMap::new(),
            auto_start: Vec::new(),
            placed: HashMap::new(),
            paste_of: HashMap::new(),
            notes: Vec::new(),
            next_gen: 0,
        }
    }

    /// `paste` is the id of the paste's first link: unique, and kept with its links
    /// (`IntakeChoices.paste`) across a restart.
    fn open(&mut self, paste: u64, intake: Intake) {
        self.intakes.insert(paste, OpenIntake { intake, pending: 0, told_password_kept: HashSet::new() });
    }

    pub fn intake(&self, id: Option<u64>) -> Option<&Intake> {
        id.and_then(|i| self.intakes.get(&i)).map(|o| &o.intake)
    }

    /// A new check or scan of `link`; the generation its report must carry. One started
    /// while another runs replaces it (the old report is then ignored) and keeps its paste.
    pub fn begin(&mut self, link: LinkId, intake: Option<u64>) -> u64 {
        self.next_gen += 1;
        let carried = self.pending.remove(&link).and_then(Pending::ended);
        let intake = match (intake, carried) {
            (Some(new), _) => {
                if let Some(open) = self.intakes.get_mut(&new) {
                    open.pending += 1;
                }
                // Cannot happen (a new paste never meets a running check), but a paste
                // must never wait for a link that left it.
                if let Some(old) = carried {
                    self.finish_one(old);
                }
                Some(new)
            }
            (None, carried) => carried,
        };
        self.pending.insert(link, Pending { gen: self.next_gen, intake, stop: None });
        self.next_gen
    }

    /// A new deep scan of `link` (see `begin`); the token stops its walk.
    pub fn begin_walk(&mut self, link: LinkId) -> (u64, CancellationToken) {
        let gen = self.begin(link, None);
        let stop = CancellationToken::new();
        if let Some(p) = self.pending.get_mut(&link) {
            p.stop = Some(stop.clone());
        }
        (gen, stop)
    }

    /// Whether generation `gen` is what runs for `link` now; unlike `take_report`, the
    /// work goes on.
    pub fn is_current(&self, link: LinkId, gen: u64) -> bool {
        self.pending.get(&link).is_some_and(|p| p.gen == gen)
    }

    /// Asks the deep scan of `link`, if one runs, to stop; it still reports what it found.
    pub fn stop_walk(&self, link: LinkId) {
        if let Some(stop) = self.pending.get(&link).and_then(|p| p.stop.as_ref()) {
            stop.cancel();
        }
    }

    /// The report of generation `gen` for `link` is the current one: it ends the check.
    /// `Some(paste)` if so, `None` for a stale report.
    pub fn take_report(&mut self, link: LinkId, gen: u64) -> Option<Option<u64>> {
        if self.pending.get(&link)?.gen != gen {
            return None;
        }
        self.pending.remove(&link).map(Pending::ended)
    }

    /// Ends whatever runs for `link` without waiting for its report.
    pub fn cancel(&mut self, link: LinkId) {
        self.placed.remove(&link);
        if let Some(Some(intake)) = self.pending.remove(&link).map(Pending::ended) {
            self.finish_one(intake);
        }
    }

    pub fn finish_one(&mut self, intake: u64) {
        if let Some(open) = self.intakes.get_mut(&intake) {
            open.pending = open.pending.saturating_sub(1);
        }
    }

    /// Forgets the pastes whose links are all checked.
    fn forget_finished(&mut self) {
        self.intakes.retain(|_, o| o.pending > 0);
    }

    /// Whether a check of a link of `paste` is still running for any of `links`.
    fn checking_any(&self, paste: u64, links: &[LinkId]) -> bool {
        links.iter().any(|l| self.pending.get(l).is_some_and(|p| p.intake == Some(paste)))
    }
}

/// The checker the settings ask for: so many checks at once, so many per host.
pub(super) fn checker_for(settings: &Settings) -> Checker {
    let g = &settings.grabber;
    Checker::new(g.check_parallel as usize, g.check_per_host as usize)
}

/// Only links whose check found them (or could not tell) can be downloaded.
pub(super) fn movable(link: &LinkInfo) -> bool {
    matches!(link.availability, Availability::Online | Availability::Unknown) && link.state != LinkState::Checking
}

impl Actor {
    pub(super) fn add_links(&mut self, req: AddLinksRequest) -> Result<(), EngineError> {
        let urls = find_urls(&req.text);
        if urls.is_empty() {
            return Err(EngineError(NO_LINKS_FOUND.into()));
        }
        self.take_in(urls, Intake::new(Overrides::from_request(&req), None, None));
        self.after_grabber_change(Vec::new());
        Ok(())
    }

    /// Puts the links not yet in either list into the Grabber at once, checking (or
    /// unsupported, which is never checked), and starts their checks (a page its plugin
    /// expands is crawled instead, see `on_expanded`). Returns how many were new.
    pub(super) fn take_in(&mut self, urls: Vec<Url>, intake: Intake) -> usize {
        let mut known = self.known_links();
        let fresh: Vec<Url> = urls.into_iter().filter(|u| known.insert(normalize_for_dedupe(u))).collect();
        if fresh.is_empty() {
            return 0;
        }
        let count = fresh.len();
        let ids: Vec<LinkId> = fresh.iter().map(|_| self.model.new_link_id()).collect();
        let paste = ids[0].0;
        self.grabber.open(paste, intake.clone());
        let choices = intake.overrides.choices(paste);
        let now = unix_now();
        let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
        let mut checks = Vec::new();
        let mut unsupported = Vec::new();
        for (url, id) in fresh.into_iter().zip(ids) {
            let supported = self.registry.find(&url).is_some();
            let link = LinkInfo { pending_intake: Some(choices.clone()), ..grabber_link(id, &url, now, supported) };
            let package = self.place_new(link, &intake, &mut grouper);
            self.grabber.placed.insert(id, package);
            self.grabber.paste_of.insert(id, paste);
            if supported {
                let gen = self.grabber.begin(id, Some(paste));
                checks.push((id, gen, url));
            } else {
                unsupported.push(id);
            }
        }
        // Nothing to wait for: an unsupported link is as checked as it will get.
        let mut auto_add = Vec::new();
        for id in unsupported {
            let placed = self.grabber.placed.remove(&id);
            self.finish_link(id, Some(paste), placed, &mut grouper, &mut auto_add);
        }
        self.settle_leavers(&mut grouper);
        self.start_checks(checks);
        // Unsupported links are never auto added; the list stays empty.
        debug_assert!(auto_add.is_empty());
        count
    }

    /// At startup: links still carrying their paste's choices were not placed yet (a
    /// shutdown cut their check off). They are checked again and then go through the
    /// same path as a fresh paste with those choices: filter, packagizer, grouping,
    /// enabled and priority, auto add and auto start. Such a link found in Downloads
    /// (moved there by hand) is placed already.
    pub(super) fn resume_pastes(&mut self) {
        let mut pastes: HashMap<u64, Vec<LinkId>> = HashMap::new();
        let mut done = Vec::new();
        for list in [ListKind::Grabber, ListKind::Downloads] {
            for l in self.model.links_in(list) {
                match (&l.pending_intake, list) {
                    (Some(c), ListKind::Grabber) => pastes.entry(c.paste).or_default().push(l.id),
                    (Some(_), ListKind::Downloads) => done.push(l.id),
                    (None, _) => {}
                }
            }
        }
        for id in done {
            self.placed_for_good(id);
        }
        let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
        let mut checks = Vec::new();
        let mut unsupported = Vec::new();
        for (paste, ids) in pastes {
            let Some(choices) = self.model.link(ids[0]).and_then(|l| l.pending_intake.clone()) else { continue };
            self.grabber.open(paste, Intake::new(Overrides::from_choices(&choices), None, None));
            for id in ids {
                let Some(link) = self.model.link_mut(id) else { continue };
                let url = Url::parse(&link.url).ok().filter(|u| self.registry.find(u).is_some());
                let package = link.package_id;
                match url {
                    Some(url) => {
                        link.state = LinkState::Checking;
                        checks.push((id, self.grabber.begin(id, Some(paste)), url));
                    }
                    None => {
                        link.availability = Availability::Unsupported;
                        link.state = LinkState::Queued;
                        unsupported.push((id, paste));
                    }
                }
                self.grabber.placed.insert(id, package);
                self.grabber.paste_of.insert(id, paste);
                self.touch_link(id);
            }
        }
        let mut auto_add = Vec::new();
        for (id, paste) in unsupported {
            let placed = self.grabber.placed.remove(&id);
            self.finish_link(id, Some(paste), placed, &mut grouper, &mut auto_add);
        }
        self.settle_leavers(&mut grouper);
        self.start_checks(checks);
    }

    /// Normalised keys of every link in either list, for telling duplicates apart.
    fn known_links(&self) -> HashSet<String> {
        self.model
            .links_in(ListKind::Grabber)
            .chain(self.model.links_in(ListKind::Downloads))
            .filter_map(|l| Url::parse(&l.url).ok())
            .map(|u| normalize_for_dedupe(&u))
            .collect()
    }

    /// A new link's first place: its package as far as the URL tells.
    fn place_new(&mut self, link: LinkInfo, intake: &Intake, grouper: &mut Grouper) -> PackageId {
        let source = intake.source.clone().unwrap_or_else(|| link.url.clone());
        let date = LocalDate::of_unix(link.added_at);
        let placement = place(&link, &source, &intake.overrides, &self.settings, date);
        let paste = link.pending_intake.as_ref().map(|c| c.paste);
        let package = self.target_package(intake.home, &placement, paste, grouper);
        let id = link.id;
        let name = grouper.take_name(&self.model, package, &link.name);
        self.model.insert_link(LinkInfo { package_id: package, name, ..link });
        if let Some(p) = self.model.package_mut(package) {
            insert_in_order(&mut p.links, id);
        }
        self.touch_link(id);
        self.touch_package(package);
        package
    }

    /// `home` if it is still a Grabber package, else the Grabber package of the same name
    /// and folder, else a new one at the end of the Grabber list. `paste` is the paste
    /// the link being placed came with.
    fn target_package(
        &mut self,
        home: Option<PackageId>,
        placement: &Placement,
        paste: Option<u64>,
        grouper: &mut Grouper,
    ) -> PackageId {
        let home = home.filter(|h| self.model.package(*h).is_some_and(|p| p.list == ListKind::Grabber));
        if let Some(found) = home.or_else(|| grouper.find(&placement.package_name, &placement.save_to)) {
            self.apply_paste_choices(found, placement, paste);
            return found;
        }
        let id = self.model.new_package_id();
        let package = PackageInfo {
            id,
            list: ListKind::Grabber,
            name: placement.package_name.clone(),
            save_to: placement.save_to.clone(),
            comment: String::new(),
            priority: placement.package_priority,
            archive_password: placement.archive_password.clone(),
            auto_extract: placement.auto_extract,
            extract_state: ExtractState::Idle,
            links: Vec::new(),
            added_at: unix_now(),
            finish_announced: false,
            extracted: Vec::new(),
        };
        grouper.add_package(&package);
        let end = self.model.list(ListKind::Grabber).len();
        self.model.insert_package(package, end);
        self.touch_package(id);
        self.touch_list(ListKind::Grabber);
        id
    }

    /// What the user chose for a paste, when its links join a package that is already
    /// there. The rule:
    /// - per link (priority, enabled): applied to the links that came with the paste,
    ///   where they are placed (`finish_link`), never to the package's other links;
    /// - per package, the package keeps its own: its priority, its auto-extract switch
    ///   (which always has a value) and its folder (the same by how it was found);
    /// - its archive password is filled in when it has none. One it already has is kept,
    ///   since a package holds one password and has no list of further ones to try; the
    ///   user is then told, once per paste and package and without naming a password,
    ///   that the one typed was not taken.
    fn apply_paste_choices(&mut self, package: PackageId, placement: &Placement, paste: Option<u64>) {
        let Some(typed) = placement.archive_password.as_deref().filter(|p| !p.is_empty()) else { return };
        let Some(p) = self.model.package_mut(package) else { return };
        match p.archive_password.as_deref().filter(|own| !own.is_empty()) {
            None => {
                p.archive_password = Some(typed.to_string());
                self.touch_package(package);
            }
            Some(own) if own == typed => {}
            Some(_) => {
                let name = p.name.clone();
                let first_time = paste
                    .and_then(|id| self.grabber.intakes.get_mut(&id))
                    .is_none_or(|open| open.told_password_kept.insert(package));
                if first_time {
                    self.grabber.notes.push(format!(
                        "The package \"{name}\" already has an archive password. It was kept; the one entered \
                         with the new links was not applied. Change it in the package's properties if needed."
                    ));
                }
            }
        }
    }

    /// Check reports: the facts go to the links, which are then filtered and packaged.
    pub(super) fn on_checked(&mut self, reports: Vec<super::checks::CheckReport>) {
        let mut grouper = Grouper::new(&self.model, ListKind::Grabber);
        let mut auto_add = Vec::new();
        for report in reports {
            let Some(paste) = self.grabber.take_report(report.link, report.gen) else { continue };
            let placed = self.grabber.placed.remove(&report.link);
            if self.model.link(report.link).is_some() {
                self.apply_check(report.link, report.result, &mut grouper, paste.is_some());
                self.finish_link(report.link, paste, placed, &mut grouper, &mut auto_add);
            }
            if let Some(paste) = paste {
                self.grabber.finish_one(paste);
            }
        }
        self.settle_leavers(&mut grouper);
        self.after_grabber_change(auto_add);
    }

    /// Size, availability, resumability and checksum as the check found them; the name
    /// too, but only on the link's `first` check (the one of its paste). Later checks never
    /// rename: the link may have a file or `.part` under its name, or the user's own name.
    /// The link is checked now; a check never fails a link.
    fn apply_check(&mut self, id: LinkId, result: CheckResult, grouper: &mut Grouper, first: bool) {
        let Some(link) = self.model.link(id) else { return };
        let (package, old_name) = (link.package_id, link.name.clone());
        let in_grabber = self.model.package(package).is_some_and(|p| p.list == ListKind::Grabber);
        // A plugin is outside code: its name is made safe like any name from a server.
        let wanted = sanitize_file_name(&result.name);
        let name = if !first || wanted == old_name {
            old_name
        } else if in_grabber {
            grouper.release_name(&self.model, package, &old_name);
            grouper.take_name(&self.model, package, &wanted)
        } else {
            // Moved to Downloads while checking (rare): unique among its new siblings.
            let others: HashSet<String> =
                self.model.links_of(package).filter(|l| l.id != id).map(|l| l.name.to_lowercase()).collect();
            crate::packaging::unique_name(&wanted, |n| others.contains(&n.to_lowercase()))
        };
        let Some(link) = self.model.link_mut(id) else { return };
        link.name = name;
        link.size = result.size.or(link.size);
        link.availability = result.availability;
        link.resumable = result.resumable;
        // A checksum already known (from a checksum file) is not lost to a check
        // that found none.
        link.checksum = result.checksum.or(link.checksum.take());
        if link.state == LinkState::Checking {
            link.state = LinkState::Queued;
        }
        self.touch_link(id);
        // A Downloads link was waiting for this check before it could run.
        if !in_grabber {
            self.affect(package);
        }
    }

    /// After its check: filter rules drop the link; a new link then gets its packagizer
    /// settings and package (unless the user moved it from `placed` meanwhile); with auto
    /// add on it is queued to move to Downloads.
    fn finish_link(
        &mut self,
        id: LinkId,
        paste: Option<u64>,
        placed: Option<PackageId>,
        grouper: &mut Grouper,
        auto_add: &mut Vec<LinkId>,
    ) {
        let Some(link) = self.model.link(id) else { return };
        // Confirmed or moved meanwhile: the list's own rules apply there.
        if !self.model.package(link.package_id).is_some_and(|p| p.list == ListKind::Grabber) {
            return self.placed_for_good(id);
        }
        let intake = self.grabber.intake(paste).cloned();
        let source = intake.as_ref().and_then(|i| i.source.clone()).unwrap_or_else(|| link.url.clone());
        if is_filtered(&self.settings.filters, link, &source) {
            self.drop_grabber_link(id, grouper);
            return;
        }
        let moved_by_user = placed.is_some_and(|p| p != link.package_id);
        if let Some(intake) = intake.filter(|_| !moved_by_user) {
            let date = LocalDate::of_unix(link.added_at);
            let placement = place(link, &source, &intake.overrides, &self.settings, date);
            let target = self.target_package(intake.home, &placement, paste, grouper);
            self.move_within_grabber(id, target, grouper);
            if let Some(link) = self.model.link_mut(id) {
                link.enabled = placement.enabled;
                link.priority = placement.link_priority;
                self.touch_link(id);
            }
            if let Some(paste) = paste.filter(|_| placement.auto_start) {
                if !self.grabber.auto_start.contains(&(paste, target)) {
                    self.grabber.auto_start.push((paste, target));
                }
            }
        }
        self.placed_for_good(id);
        if self.settings.grabber.auto_add && self.model.link(id).is_some_and(movable) {
            auto_add.push(id);
        }
    }

    /// A page whose expansion found nothing to replace it (or that left the Grabber
    /// meanwhile) stays as what it is: a web page, waiting, placed for good (a restart
    /// does not crawl it again; "check again" does).
    pub(super) fn keep_page(&mut self, id: LinkId) {
        self.grabber.placed.remove(&id);
        self.placed_for_good(id);
        let Some(link) = self.model.link_mut(id) else { return };
        link.availability = Availability::WebPage;
        if link.state == LinkState::Checking {
            link.state = LinkState::Queued;
        }
        let package = link.package_id;
        self.touch_link(id);
        // Moved to Downloads meanwhile, as `apply_check` does: its package is judged
        // again now that the link no longer waits.
        if !self.model.package(package).is_some_and(|p| p.list == ListKind::Grabber) {
            self.affect(package);
        }
    }

    /// The link's first check and placement are done: its paste's choices are no longer
    /// kept with it, saved in the same change as the placement.
    fn placed_for_good(&mut self, id: LinkId) {
        if let Some(link) = self.model.link_mut(id) {
            if link.pending_intake.take().is_some() {
                self.touch_link(id);
            }
        }
    }

    /// Puts a Grabber link into another Grabber package; a package left empty goes.
    fn move_within_grabber(&mut self, id: LinkId, target: PackageId, grouper: &mut Grouper) {
        let Some(link) = self.model.link(id) else { return };
        let (from, name) = (link.package_id, link.name.clone());
        if from == target {
            return;
        }
        grouper.release_name(&self.model, from, &name);
        self.leave_package(id, from, grouper);
        let name = grouper.take_name(&self.model, target, &name);
        if let Some(link) = self.model.link_mut(id) {
            link.package_id = target;
            link.name = name;
        }
        if let Some(p) = self.model.package_mut(target) {
            insert_in_order(&mut p.links, id);
        }
        self.touch_link(id);
        self.touch_package(target);
    }

    /// `id` leaves the order of `package` once this change ends (`settle_leavers`).
    fn leave_package(&mut self, id: LinkId, package: PackageId, grouper: &mut Grouper) {
        grouper.leave(package, id);
        self.touch_package(package);
    }

    /// Takes the links that left packages during this change out of their order, one
    /// pass per package; a package left empty is removed.
    pub(super) fn settle_leavers(&mut self, grouper: &mut Grouper) {
        for (package, gone) in grouper.leavers() {
            let Some(p) = self.model.package_mut(package) else { continue };
            p.links.retain(|l| !gone.contains(l));
            if p.links.is_empty() {
                grouper.forget_package(package);
                self.drop_package(package);
            }
        }
    }

    /// Removes a Grabber link from the list (and from the store).
    pub(super) fn drop_grabber_link(&mut self, id: LinkId, grouper: &mut Grouper) {
        let Some(link) = self.model.link(id) else { return };
        let (package, name) = (link.package_id, link.name.clone());
        grouper.release_name(&self.model, package, &name);
        self.grabber.cancel(id);
        self.leave_package(id, package, grouper);
        self.model.take_link(id);
        self.forget_link(id);
    }

    /// The last step of every grabber change: links checked for auto add go to
    /// Downloads (and are started when their paste asked for a start at once); each
    /// package asked to auto start whose links of that paste are all checked is
    /// confirmed and the run started; then the scheduler runs.
    pub(super) fn after_grabber_change(&mut self, auto_add: Vec<LinkId>) {
        self.grabber.forget_finished();
        for text in std::mem::take(&mut self.grabber.notes) {
            self.emit(EngineEvent::Notice(Notice::Warning { text }));
        }
        // Auto add and "start at once" together: the user asked for both, so the links
        // auto add moves are started too. Noted before the move, while each link's
        // Grabber package still says which auto start it belongs to.
        let to_start: Vec<LinkId> = auto_add.iter().copied().filter(|id| self.starts_at_once(*id)).collect();
        if !auto_add.is_empty() {
            self.move_to_downloads(auto_add, Arrival::AutoAdd);
        }
        let mut arrived = to_start.iter().any(|id| self.in_downloads(*id));
        let mut links = Vec::new();
        let mut waiting = Vec::new();
        for (paste, package) in std::mem::take(&mut self.grabber.auto_start) {
            // Confirmed, emptied or removed meanwhile: nothing left to start.
            let Some(p) = self.model.package(package).filter(|p| p.list == ListKind::Grabber) else { continue };
            if self.grabber.checking_any(paste, &p.links) {
                waiting.push((paste, package));
            } else {
                links.extend(p.links.iter().copied());
            }
        }
        self.grabber.auto_start = waiting;
        if !links.is_empty() {
            self.move_to_downloads(links, Arrival::Confirmed);
            arrived = true;
        }
        match arrived {
            // Not `start`: that would also queue every link the user stopped by hand.
            true => self.run_for_arrivals(),
            false => self.schedule(),
        }
    }

    /// Whether `id` is a link of a paste asked to start at once, in the Grabber package
    /// that request is noted for.
    fn starts_at_once(&self, id: LinkId) -> bool {
        let paste = self.grabber.paste_of.get(&id);
        let package = self.model.link(id).map(|l| l.package_id);
        matches!((paste, package), (Some(paste), Some(package)) if self.grabber.auto_start.contains(&(*paste, package)))
    }

    fn in_downloads(&self, id: LinkId) -> bool {
        self.model
            .link(id)
            .and_then(|l| self.model.package(l.package_id))
            .is_some_and(|p| p.list == ListKind::Downloads)
    }
}

/// A link as pasted: named after its URL, checking unless no plugin handles it.
fn grabber_link(id: LinkId, url: &Url, now: i64, supported: bool) -> LinkInfo {
    LinkInfo {
        id,
        package_id: PackageId(0),
        url: url.to_string(),
        name: file_name_from_response(url, None),
        host: link_host(url),
        size: None,
        state: if supported { LinkState::Checking } else { LinkState::Queued },
        availability: if supported { Availability::Unknown } else { Availability::Unsupported },
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: crate::transfer::checksum_from_url(url),
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: now,
        finished_at: None,
        comment: String::new(),
        pending_intake: None,
        scan_progress: None,
    }
}
