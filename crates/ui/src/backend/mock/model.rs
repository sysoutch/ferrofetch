//! The mock's lists and its answers to every command. Behaviour is simplified but
//! follows the engine's events: whatever changes is announced the way the engine would.

use std::collections::HashMap;
use std::time::Duration;

use ferrofetch_shared::{
    AddLinksRequest, AppInfo, Availability, EngineEvent, ExtractState, LinkId, LinkInfo, LinkPatch,
    LinkState, ListKind, LoginHost, MoveTarget, Notice, PackageId, PackageInfo, PackagePatch,
    Priority, ProgressTick, PromptAnswer, PromptKind, RemoveMode, RunState, Selection, Settings,
    Snapshot, UserPrompt, SETTINGS_CHANGED_MEANWHILE,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::fixtures;

/// Slowest and fastest simulated speed of one download, bytes per second.
const MIN_SPEED_BPS: u64 = 300 * 1024;
const MAX_SPEED_BPS: u64 = 4 * 1024 * 1024;
/// What the engine lets a paused transfer move (its `PAUSE_TRICKLE_BPS`).
const PAUSE_TRICKLE_BPS: u64 = 10 * 1024;
/// Connections a simulated download reports.
const SIMULATED_CONNECTIONS: u8 = 4;
/// Extraction progress per tick, in percent.
const EXTRACT_STEP: u8 = 2;
/// Size given to pasted links (the mock has nothing to check them against).
const PASTED_LINK_SIZE: u64 = 48 * 1024 * 1024;
const MS_PER_SEC: f64 = 1000.0;

pub struct Model {
    /// Display order across both lists; each list's order is its packages in this order.
    pub packages: Vec<PackageInfo>,
    pub links: HashMap<LinkId, LinkInfo>,
    pub run_state: RunState,
    pub settings: Settings,
    pub warnings: Vec<String>,
    pub prompts: Vec<UserPrompt>,
    pub next_id: u64,
    pub rng: u64,
    /// Saves refused as based on an older revision, for the debug triggers.
    pub refused_saves: u32,
}

type Outcome = Result<(Value, Vec<EngineEvent>), String>;

fn arg<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    let value = args.get(name).cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|_| format!("The argument `{name}` could not be read."))
}

fn done(events: Vec<EngineEvent>) -> Outcome {
    Ok((Value::Null, events))
}

fn now_secs() -> i64 {
    (js_sys::Date::now() / MS_PER_SEC) as i64
}

impl Model {
    pub fn handle(&mut self, cmd: &str, args: &Value) -> Outcome {
        match cmd {
            "snapshot" => Ok((
                serde_json::to_value(self.snapshot()).map_err(|e| e.to_string())?,
                Vec::new(),
            )),
            "add_links" => self.add_links(arg(args, "req")?),
            "confirm" => self.confirm(arg(args, "sel")?),
            "scan_page" | "download_anyway" => {
                let id: LinkId = arg(args, "link")?;
                self.edit_links(&[id], |l| {
                    l.availability = Availability::Online;
                    l.state = LinkState::Queued;
                })
            }
            "recheck" => {
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| l.availability = Availability::Online)
            }
            "remove" => {
                let _mode: RemoveMode = arg(args, "mode")?;
                self.remove(arg(args, "sel")?)
            }
            "set_enabled" => {
                let enabled: bool = arg(args, "enabled")?;
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| l.enabled = enabled)
            }
            "set_priority" => {
                let p: Priority = arg(args, "p")?;
                let sel: Selection = arg(args, "sel")?;
                let mut events = self.edit_packages(&sel.packages, |pkg| pkg.priority = p);
                events.extend(
                    self.edit_links(&self.selected_links(&sel), |l| l.priority = p)?
                        .1,
                );
                done(events)
            }
            "move_items" => self.move_items(arg(args, "sel")?, arg(args, "to")?),
            "sort_list" => self.sort_list(
                arg(args, "list")?,
                arg(args, "column")?,
                arg(args, "ascending")?,
            ),
            "update_package" => {
                let patch: PackagePatch = arg(args, "p")?;
                done(self.edit_packages(&[patch.id], |pkg| apply_package_patch(pkg, &patch)))
            }
            "update_link" => {
                let patch: LinkPatch = arg(args, "p")?;
                self.edit_links(&[patch.id], |l| {
                    if let Some(name) = &patch.name {
                        l.name = name.clone();
                    }
                    if let Some(comment) = &patch.comment {
                        l.comment = comment.clone();
                    }
                })
            }
            "merge_packages" => self.merge(arg(args, "sel")?, arg(args, "name")?),
            "split_to_new_package" => self.split(arg(args, "links")?, arg(args, "name")?),
            "extract_now" => {
                let sel: Selection = arg(args, "sel")?;
                done(self.edit_packages(&sel.packages, |pkg| {
                    pkg.extract_state = ExtractState::Extracting { percent: 0 };
                }))
            }
            "start" => done(self.start()),
            "stop" => done(self.stop()),
            "set_paused" => {
                let paused: bool = arg(args, "paused")?;
                done(self.set_paused(paused))
            }
            "stop_after_current" => {
                let on: bool = arg(args, "on")?;
                let target = match (on, self.run_state) {
                    (true, RunState::Running | RunState::Paused) => RunState::StoppingAfterCurrent,
                    (false, RunState::StoppingAfterCurrent) => RunState::Running,
                    (_, current) => current,
                };
                done(self.set_run_state(target))
            }
            "force_start" => {
                // Like the engine: the links start now, whatever the run state, which
                // stays as it is. Finished links are left alone.
                let ids: Vec<LinkId> = self
                    .selected_links(&arg(args, "sel")?)
                    .into_iter()
                    .filter(|id| {
                        self.links
                            .get(id)
                            .is_some_and(|l| l.state != LinkState::Finished)
                    })
                    .collect();
                self.edit_links(&ids, |l| l.state = LinkState::Downloading)
            }
            "stop_items" => {
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| {
                    if matches!(l.state, LinkState::Downloading | LinkState::Queued) {
                        l.state = LinkState::Stopped;
                        l.speed_bps = 0;
                        l.eta_secs = None;
                    }
                })
            }
            "reset" => {
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| {
                    l.state = LinkState::Queued;
                    l.bytes_loaded = 0;
                    l.speed_bps = 0;
                    l.eta_secs = None;
                    l.finished_at = None;
                })
            }
            "retry" => {
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| {
                    if matches!(
                        l.state,
                        LinkState::Failed { .. } | LinkState::Stopped | LinkState::Skipped { .. }
                    ) {
                        l.state = LinkState::Queued;
                    }
                })
            }
            "update_settings" => {
                // The engine's rule: only a save based on the current revision is taken;
                // the login list stays the engine's own.
                let mut new: Settings = arg(args, "s")?;
                if new.revision != self.settings.revision {
                    self.refused_saves += 1;
                    return Err(SETTINGS_CHANGED_MEANWHILE.into());
                }
                new.login_hosts = self.settings.login_hosts.clone();
                new.revision = self.settings.revision + 1;
                self.settings = new;
                done(vec![EngineEvent::SettingsChanged(self.settings.clone())])
            }
            "set_login" => {
                let host: String = arg(args, "host")?;
                let user: String = arg(args, "user")?;
                // The password would go to the credential store; the mock keeps none.
                let _: String = arg(args, "password")?;
                self.settings.login_hosts.retain(|h| h.host != host);
                self.settings.login_hosts.push(LoginHost {
                    host,
                    username: user,
                });
                self.settings.revision += 1;
                done(vec![EngineEvent::SettingsChanged(self.settings.clone())])
            }
            "remove_login" => {
                let host: String = arg(args, "host")?;
                self.settings.login_hosts.retain(|h| h.host != host);
                self.settings.revision += 1;
                done(vec![EngineEvent::SettingsChanged(self.settings.clone())])
            }
            "answer_prompt" => self.answer_prompt(arg(args, "id")?, arg(args, "answer")?),
            "app_info" => Ok((
                serde_json::to_value(AppInfo {
                    version: env!("CARGO_PKG_VERSION").into(),
                    data_dir: "(browser mock, nothing is saved)".into(),
                })
                .map_err(|e| e.to_string())?,
                Vec::new(),
            )),
            "open_folder" => {
                let _: String = arg(args, "path")?;
                done(Vec::new())
            }
            "open_file" => {
                let _: LinkId = arg(args, "link")?;
                done(Vec::new())
            }
            "pick_folder" => Ok((
                Value::from("C:\\Users\\Public\\Downloads\\Picked"),
                Vec::new(),
            )),
            "read_text_file" => {
                let _: String = arg(args, "path")?;
                Ok((
                    Value::from("https://files.example.net/from-a-file.zip"),
                    Vec::new(),
                ))
            }
            other => Err(format!("The mock does not answer `{other}`.")),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let links = self
            .packages
            .iter()
            .flat_map(|p| p.links.iter())
            .filter_map(|id| self.links.get(id).cloned())
            .collect();
        Snapshot {
            packages: self.packages.clone(),
            links,
            run_state: self.run_state,
            settings: self.settings.clone(),
            warnings: self.warnings.clone(),
            prompts: self.prompts.clone(),
        }
    }

    /// One progress step: downloads advance, finish and make room for queued ones;
    /// extraction advances.
    pub fn tick(&mut self, dt: Duration) -> Vec<EngineEvent> {
        let mut events = self.tick_extraction();
        let downloading: Vec<LinkId> = self.downloading();
        // Stopped, only links started by hand (force start) move.
        if self.run_state == RunState::Stopped && downloading.is_empty() {
            return events;
        }
        let limit = if self.run_state == RunState::Paused {
            // Like the engine: paused transfers keep trickling, whatever the limit is.
            Some(PAUSE_TRICKLE_BPS)
        } else {
            (self.settings.general.speed_limit_enabled)
                .then_some(self.settings.general.speed_limit_bps)
                .flatten()
        };
        let limit_share = limit.map(|limit| limit / downloading.len().max(1) as u64);

        let mut ticks = Vec::new();
        let mut finished = Vec::new();
        for id in downloading {
            let mut speed = self.random_between(MIN_SPEED_BPS, MAX_SPEED_BPS);
            if let Some(share) = limit_share {
                speed = speed.min(share);
            }
            let Some(link) = self.links.get_mut(&id) else {
                continue;
            };
            let step = (speed as f64 * dt.as_secs_f64()) as u64;
            link.bytes_loaded = link.bytes_loaded.saturating_add(step);
            link.speed_bps = speed;
            link.connections = SIMULATED_CONNECTIONS;
            let size = link.size.unwrap_or(u64::MAX);
            if link.bytes_loaded >= size {
                link.bytes_loaded = size;
                link.state = LinkState::Finished;
                link.speed_bps = 0;
                link.eta_secs = None;
                link.connections = 0;
                link.finished_at = Some(now_secs());
                finished.push(id);
                continue;
            }
            link.eta_secs = (speed > 0).then(|| (size - link.bytes_loaded) / speed);
            ticks.push(ProgressTick {
                id,
                bytes_loaded: link.bytes_loaded,
                speed_bps: link.speed_bps,
                eta_secs: link.eta_secs,
                connections: link.connections,
            });
        }
        if !ticks.is_empty() {
            events.push(EngineEvent::Progress(ticks));
        }
        if !finished.is_empty() {
            events.push(self.links_event(&finished));
            events.extend(self.announce_finished_packages(&finished));
        }
        events.extend(self.fill_slots());
        // The engine's idle check: stopping-after-current ends when nothing runs;
        // running or paused end when nothing runs and nothing is left to run.
        if self.downloading().is_empty() {
            let nothing_queued = self.next_queued().is_none();
            let ends = match self.run_state {
                RunState::StoppingAfterCurrent => true,
                RunState::Running | RunState::Paused => nothing_queued,
                RunState::Stopped => false,
            };
            if ends {
                if self.run_state != RunState::StoppingAfterCurrent {
                    events.push(EngineEvent::Notice(Notice::AllFinished));
                }
                events.extend(self.set_run_state(RunState::Stopped));
            }
        }
        events
    }

    /// A change the engine makes itself (as when it learns an archive password): the
    /// revision goes up. Returns its `SettingsChanged` event for the caller to send.
    pub fn learn_password(&mut self) -> EngineEvent {
        let learned = format!("learned-{}", self.settings.extraction.passwords.len() + 1);
        self.settings.extraction.passwords.push(learned);
        self.settings.revision += 1;
        EngineEvent::SettingsChanged(self.settings.clone())
    }

    pub fn open_prompt(&mut self, kind: &str) -> Vec<EngineEvent> {
        let kind = match kind {
            "file_exists" => PromptKind::FileExists {
                path:
                    "C:\\Users\\Public\\Downloads\\Ubuntu 26.04 ISO\\ubuntu-26.04-desktop-amd64.iso"
                        .into(),
            },
            "archive_password" => PromptKind::ArchivePassword {
                archive: "holiday-photos-2026.part1.rar".into(),
            },
            _ => PromptKind::Plugin {
                text: "The host asks which mirror to use (eu or us).".into(),
            },
        };
        let prompt = UserPrompt {
            id: self.new_id(),
            kind,
        };
        let mut events = Vec::new();
        // A file-exists question belongs to the link waiting for input, so answering it
        // visibly moves that link on.
        if matches!(prompt.kind, PromptKind::FileExists { .. }) {
            let waiting: Vec<LinkId> = self
                .links
                .values()
                .filter(|l| matches!(l.state, LinkState::NeedsInput { .. }))
                .map(|l| l.id)
                .collect();
            for id in &waiting {
                if let Some(link) = self.links.get_mut(id) {
                    link.state = LinkState::NeedsInput {
                        prompt_id: prompt.id,
                    };
                }
            }
            if !waiting.is_empty() {
                events.push(self.links_event(&waiting));
            }
        }
        self.prompts.push(prompt.clone());
        events.push(EngineEvent::Prompt(prompt));
        events
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// xorshift: deterministic jitter, no dependency for a fake.
    fn random_between(&mut self, low: u64, high: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        low + self.rng % (high - low)
    }

    fn package_index(&self, id: PackageId) -> Option<usize> {
        self.packages.iter().position(|p| p.id == id)
    }

    fn list_of(&self, link: &LinkInfo) -> Option<ListKind> {
        self.package_index(link.package_id)
            .map(|i| self.packages[i].list)
    }

    fn selected_links(&self, sel: &Selection) -> Vec<LinkId> {
        let mut ids = sel.links.clone();
        for pkg in self
            .packages
            .iter()
            .filter(|p| sel.packages.contains(&p.id))
        {
            ids.extend(pkg.links.iter().copied());
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn downloading(&self) -> Vec<LinkId> {
        let mut ids: Vec<LinkId> = self
            .links
            .values()
            .filter(|l| l.state == LinkState::Downloading)
            .map(|l| l.id)
            .collect();
        ids.sort_unstable();
        ids
    }

    fn next_queued(&self) -> Option<LinkId> {
        self.packages
            .iter()
            .filter(|p| p.list == ListKind::Downloads)
            .flat_map(|p| p.links.iter())
            .find(|id| {
                self.links.get(id).is_some_and(|l| {
                    l.enabled
                        && l.state == LinkState::Queued
                        && l.availability != Availability::Offline
                })
            })
            .copied()
    }

    /// Starts queued downloads until `max_downloads` run, like the engine's scheduler.
    fn fill_slots(&mut self) -> Vec<EngineEvent> {
        if self.run_state != RunState::Running {
            return Vec::new();
        }
        let max = self.settings.general.max_downloads as usize;
        let mut started = Vec::new();
        while self.downloading().len() < max {
            let Some(id) = self.next_queued() else {
                break;
            };
            if let Some(link) = self.links.get_mut(&id) {
                link.state = LinkState::Downloading;
            }
            started.push(id);
        }
        if started.is_empty() {
            Vec::new()
        } else {
            vec![self.links_event(&started)]
        }
    }

    fn set_run_state(&mut self, state: RunState) -> Vec<EngineEvent> {
        if self.run_state == state {
            return Vec::new();
        }
        self.run_state = state;
        let mut events = vec![EngineEvent::RunStateChanged(state)];
        events.extend(self.fill_slots());
        events
    }

    fn stop(&mut self) -> Vec<EngineEvent> {
        let running = self.downloading();
        for id in &running {
            if let Some(link) = self.links.get_mut(id) {
                link.state = LinkState::Queued;
                link.speed_bps = 0;
                link.eta_secs = None;
                link.connections = 0;
            }
        }
        let mut events = self.set_run_state(RunState::Stopped);
        if !running.is_empty() {
            events.push(self.links_event(&running));
        }
        events
    }

    /// Like the engine: every hand-stopped link of the Downloads list is queued again,
    /// then it runs.
    fn start(&mut self) -> Vec<EngineEvent> {
        let stopped: Vec<LinkId> = self
            .packages
            .iter()
            .filter(|p| p.list == ListKind::Downloads)
            .flat_map(|p| p.links.iter().copied())
            .filter(|id| {
                self.links
                    .get(id)
                    .is_some_and(|l| l.state == LinkState::Stopped)
            })
            .collect();
        for id in &stopped {
            if let Some(link) = self.links.get_mut(id) {
                link.state = LinkState::Queued;
            }
        }
        let mut events = Vec::new();
        if !stopped.is_empty() {
            events.push(self.links_event(&stopped));
        }
        events.extend(self.set_run_state(RunState::Running));
        events.extend(self.fill_slots());
        events
    }

    /// Like the engine: pausing only acts while running, resuming only while paused.
    /// The transfers keep going at a trickle (see `tick`).
    fn set_paused(&mut self, paused: bool) -> Vec<EngineEvent> {
        match (paused, self.run_state) {
            (true, RunState::Running) => self.set_run_state(RunState::Paused),
            (false, RunState::Paused) => self.set_run_state(RunState::Running),
            _ => Vec::new(),
        }
    }

    fn tick_extraction(&mut self) -> Vec<EngineEvent> {
        let mut changed = Vec::new();
        for pkg in &mut self.packages {
            if let ExtractState::Extracting { percent } = pkg.extract_state {
                let next = percent.saturating_add(EXTRACT_STEP);
                pkg.extract_state = if next >= 100 {
                    ExtractState::Done
                } else {
                    ExtractState::Extracting { percent: next }
                };
                changed.push(pkg.clone());
            }
        }
        if changed.is_empty() {
            Vec::new()
        } else {
            vec![EngineEvent::PackagesUpserted(changed)]
        }
    }

    fn announce_finished_packages(&mut self, finished: &[LinkId]) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        let packages: Vec<PackageId> = finished
            .iter()
            .filter_map(|id| self.links.get(id).map(|l| l.package_id))
            .collect();
        for pkg in self
            .packages
            .iter_mut()
            .filter(|p| packages.contains(&p.id))
        {
            let all_done = pkg.links.iter().all(|id| {
                self.links
                    .get(id)
                    .is_none_or(|l| !l.enabled || l.state == LinkState::Finished)
            });
            if all_done && !pkg.finish_announced {
                pkg.finish_announced = true;
                events.push(EngineEvent::Notice(Notice::PackageFinished {
                    name: pkg.name.clone(),
                }));
            }
        }
        events
    }

    fn links_event(&self, ids: &[LinkId]) -> EngineEvent {
        EngineEvent::LinksUpserted(
            ids.iter()
                .filter_map(|id| self.links.get(id).cloned())
                .collect(),
        )
    }

    fn packages_event(&self, ids: &[PackageId]) -> EngineEvent {
        EngineEvent::PackagesUpserted(
            self.packages
                .iter()
                .filter(|p| ids.contains(&p.id))
                .cloned()
                .collect(),
        )
    }

    fn order_event(&self, list: ListKind) -> EngineEvent {
        EngineEvent::Reordered {
            list,
            packages: self
                .packages
                .iter()
                .filter(|p| p.list == list)
                .map(|p| p.id)
                .collect(),
        }
    }

    fn edit_links(&mut self, ids: &[LinkId], edit: impl Fn(&mut LinkInfo)) -> Outcome {
        let mut changed = Vec::new();
        for id in ids {
            if let Some(link) = self.links.get_mut(id) {
                edit(link);
                changed.push(*id);
            }
        }
        let mut events = Vec::new();
        if !changed.is_empty() {
            events.push(self.links_event(&changed));
        }
        events.extend(self.fill_slots());
        done(events)
    }

    fn edit_packages(
        &mut self,
        ids: &[PackageId],
        edit: impl Fn(&mut PackageInfo),
    ) -> Vec<EngineEvent> {
        for pkg in self.packages.iter_mut().filter(|p| ids.contains(&p.id)) {
            edit(pkg);
        }
        if ids.is_empty() {
            Vec::new()
        } else {
            vec![self.packages_event(ids)]
        }
    }

    fn add_links(&mut self, req: AddLinksRequest) -> Outcome {
        let urls: Vec<String> = req
            .text
            .split_whitespace()
            .filter(|w| w.starts_with("http://") || w.starts_with("https://"))
            .map(str::to_string)
            .collect();
        if urls.is_empty() {
            return Err("The text contains no links.".into());
        }
        let package_id = PackageId(self.new_id());
        let paste_time = now_secs();
        let mut ids = Vec::new();
        for url in urls {
            let id = LinkId(self.new_id());
            let name = url.rsplit('/').next().unwrap_or(&url).to_string();
            let host = url
                .split("://")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap_or_default()
                .to_string();
            self.links.insert(
                id,
                fixtures::link(
                    id,
                    package_id,
                    &host,
                    &name,
                    Some(PASTED_LINK_SIZE),
                    LinkState::Queued,
                    Availability::Online,
                    paste_time,
                ),
            );
            if let Some(link) = self.links.get_mut(&id) {
                link.url = url;
                link.priority = req.priority;
            }
            ids.push(id);
        }
        let list = if req.auto_start {
            ListKind::Downloads
        } else {
            ListKind::Grabber
        };
        let mut package = fixtures::package(
            package_id,
            list,
            req.package_name.as_deref().unwrap_or("Pasted links"),
            ids.clone(),
            paste_time,
        );
        if let Some(save_to) = req.save_to {
            package.save_to = save_to;
        }
        package.archive_password = req.archive_password;
        package.auto_extract = req.auto_extract.unwrap_or(self.settings.extraction.enabled);
        self.packages.push(package);
        let mut events = vec![self.packages_event(&[package_id]), self.links_event(&ids)];
        events.extend(self.fill_slots());
        done(events)
    }

    fn confirm(&mut self, sel: Selection) -> Outcome {
        let mut moved: Vec<PackageId> = sel.packages.clone();
        for id in &sel.links {
            if let Some(link) = self.links.get(id) {
                moved.push(link.package_id);
            }
        }
        for pkg in self.packages.iter_mut().filter(|p| moved.contains(&p.id)) {
            pkg.list = ListKind::Downloads;
        }
        let mut events = vec![
            self.packages_event(&moved),
            self.order_event(ListKind::Grabber),
            self.order_event(ListKind::Downloads),
        ];
        events.extend(self.fill_slots());
        done(events)
    }

    fn remove(&mut self, sel: Selection) -> Outcome {
        let links = self.selected_links(&sel);
        for id in &links {
            self.links.remove(id);
        }
        let mut touched = Vec::new();
        for pkg in &mut self.packages {
            let before = pkg.links.len();
            pkg.links.retain(|id| !links.contains(id));
            if pkg.links.len() != before {
                touched.push(pkg.id);
            }
        }
        let mut removed_packages = sel.packages.clone();
        removed_packages.extend(
            self.packages
                .iter()
                .filter(|p| p.links.is_empty())
                .map(|p| p.id),
        );
        self.packages.retain(|p| !removed_packages.contains(&p.id));
        touched.retain(|id| !removed_packages.contains(id));
        let mut events = vec![EngineEvent::Removed {
            packages: removed_packages,
            links,
        }];
        if !touched.is_empty() {
            events.push(self.packages_event(&touched));
        }
        done(events)
    }

    fn move_items(&mut self, sel: Selection, to: MoveTarget) -> Outcome {
        if let MoveTarget::IntoPackage { package, index } = to {
            return self.move_links_into(sel.links, package, index);
        }
        let Some(first) = sel.packages.first().and_then(|id| self.package_index(*id)) else {
            return done(Vec::new());
        };
        let list = self.packages[first].list;
        let (moving, mut rest): (Vec<PackageInfo>, Vec<PackageInfo>) = self
            .packages
            .drain(..)
            .partition(|p| sel.packages.contains(&p.id));
        // Positions count within the list, so the other list's packages are skipped.
        let in_list: Vec<usize> = rest
            .iter()
            .enumerate()
            .filter(|(_, p)| p.list == list)
            .map(|(i, _)| i)
            .collect();
        let at = match to {
            MoveTarget::Top => in_list.first().copied().unwrap_or(0),
            MoveTarget::Bottom => in_list.last().map(|i| i + 1).unwrap_or(rest.len()),
            MoveTarget::Up => {
                let before = in_list.iter().filter(|&&i| i < first).count();
                in_list.get(before.saturating_sub(1)).copied().unwrap_or(0)
            }
            MoveTarget::Down => {
                let before = in_list.iter().filter(|&&i| i < first).count();
                in_list.get(before).map(|i| i + 1).unwrap_or(rest.len())
            }
            MoveTarget::Before(target) => rest
                .iter()
                .position(|p| p.id == target)
                .unwrap_or(rest.len()),
            MoveTarget::IntoPackage { .. } => rest.len(),
        };
        let tail = rest.split_off(at.min(rest.len()));
        rest.extend(moving);
        rest.extend(tail);
        self.packages = rest;
        done(vec![self.order_event(list)])
    }

    fn move_links_into(&mut self, links: Vec<LinkId>, target: PackageId, index: usize) -> Outcome {
        let mut touched = vec![target];
        for pkg in &mut self.packages {
            let before = pkg.links.len();
            pkg.links.retain(|id| !links.contains(id));
            if pkg.links.len() != before {
                touched.push(pkg.id);
            }
        }
        if let Some(i) = self.package_index(target) {
            let at = index.min(self.packages[i].links.len());
            let tail = self.packages[i].links.split_off(at);
            self.packages[i].links.extend(links.iter().copied());
            self.packages[i].links.extend(tail);
        }
        for id in &links {
            if let Some(link) = self.links.get_mut(id) {
                link.package_id = target;
            }
        }
        let events = vec![self.packages_event(&touched), self.links_event(&links)];
        done(events)
    }

    fn sort_list(&mut self, list: ListKind, column: String, ascending: bool) -> Outcome {
        let (mut sorted, rest): (Vec<PackageInfo>, Vec<PackageInfo>) =
            self.packages.drain(..).partition(|p| p.list == list);
        match column.as_str() {
            "name" => sorted.sort_by_key(|p| p.name.to_lowercase()),
            _ => sorted.sort_by_key(|p| p.added_at),
        }
        if !ascending {
            sorted.reverse();
        }
        self.packages = rest;
        self.packages.extend(sorted);
        done(vec![self.order_event(list)])
    }

    fn merge(&mut self, sel: Selection, name: String) -> Outcome {
        let Some((&target, others)) = sel.packages.split_first() else {
            return done(Vec::new());
        };
        let moving: Vec<LinkId> = self
            .packages
            .iter()
            .filter(|p| others.contains(&p.id))
            .flat_map(|p| p.links.clone())
            .collect();
        let mut events = self.move_links_into(moving.clone(), target, usize::MAX)?.1;
        self.packages.retain(|p| !others.contains(&p.id));
        events.extend(self.edit_packages(&[target], |p| p.name = name.clone()));
        events.push(EngineEvent::Removed {
            packages: others.to_vec(),
            links: Vec::new(),
        });
        done(events)
    }

    fn split(&mut self, links: Vec<LinkId>, name: String) -> Outcome {
        let Some(list) = links
            .first()
            .and_then(|id| self.links.get(id))
            .and_then(|l| self.list_of(l))
        else {
            return done(Vec::new());
        };
        let id = PackageId(self.new_id());
        self.packages
            .push(fixtures::package(id, list, &name, Vec::new(), now_secs()));
        let mut events = self.move_links_into(links, id, 0)?.1;
        events.push(self.order_event(list));
        done(events)
    }

    /// Like the engine: an id it does not know (already answered or withdrawn) is
    /// ignored without any event. File exists: Skip settles the link as skipped,
    /// Overwrite and Rename queue it, anything else stops it. Plugin question: a text
    /// answer queues it, anything else stops it.
    fn answer_prompt(&mut self, id: u64, answer: PromptAnswer) -> Outcome {
        let Some(at) = self.prompts.iter().position(|p| p.id == id) else {
            return done(Vec::new());
        };
        let prompt = self.prompts.remove(at);
        let next = match (&prompt.kind, &answer) {
            (PromptKind::FileExists { .. }, PromptAnswer::Skip) => LinkState::Skipped {
                reason: "A file with this name already exists.".into(),
            },
            (PromptKind::FileExists { .. }, PromptAnswer::Overwrite | PromptAnswer::Rename) => {
                LinkState::Queued
            }
            (PromptKind::Plugin { .. }, PromptAnswer::Text(_)) => LinkState::Queued,
            _ => LinkState::Stopped,
        };
        let waiting: Vec<LinkId> = self
            .links
            .values()
            .filter(|l| l.state == (LinkState::NeedsInput { prompt_id: id }))
            .map(|l| l.id)
            .collect();
        let mut events = vec![EngineEvent::PromptClosed(id)];
        events.extend(self.edit_links(&waiting, |l| l.state = next.clone())?.1);
        done(events)
    }
}

fn apply_package_patch(pkg: &mut PackageInfo, patch: &PackagePatch) {
    if let Some(name) = &patch.name {
        pkg.name = name.clone();
    }
    if let Some(save_to) = &patch.save_to {
        pkg.save_to = save_to.clone();
    }
    if let Some(comment) = &patch.comment {
        pkg.comment = comment.clone();
    }
    if let Some(password) = &patch.archive_password {
        pkg.archive_password = password.clone();
    }
    if let Some(auto_extract) = patch.auto_extract {
        pkg.auto_extract = auto_extract;
    }
}

/// Notices on demand, for checking the toast host.
pub fn debug_notice(kind: &str) -> Vec<EngineEvent> {
    let notice = match kind {
        "finished" => Notice::PackageFinished {
            name: "Conference talks".into(),
        },
        "failed" => Notice::PackageFailed {
            name: "Datasets".into(),
            reason: "The disk is full.".into(),
        },
        "all" => Notice::AllFinished,
        _ => Notice::Warning {
            text: "The folder C:\\Restricted cannot be written to.".into(),
        },
    };
    vec![EngineEvent::Notice(notice)]
}
