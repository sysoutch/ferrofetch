//! The mock's lists and its answers to every command. Behaviour is simplified but
//! follows the engine's events: whatever changes is announced the way the engine would.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::Duration;

use ferrofetch_shared::view::sort::{self, Column};
use ferrofetch_shared::{normalize_settings, proxy_address, stale_proxy_passwords, PathStyle};
use ferrofetch_shared::{
    AppInfo, Availability, EngineEvent, ExtractState, LinkId, LinkInfo, LinkPatch, LinkState,
    ListKind, LoginHost, MoveTarget, Notice, PackageId, PackageInfo, PackagePatch, Priority,
    ProgressTick, PromptAnswer, PromptKind, RemoveMode, RunState, Selection, Settings, Snapshot,
    UserPrompt, SETTINGS_CHANGED_MEANWHILE,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::fixtures;
use super::grabber::PendingCheck;

/// Slowest and fastest simulated speed of one download, bytes per second.
const MIN_SPEED_BPS: u64 = 300 * 1024;
const MAX_SPEED_BPS: u64 = 4 * 1024 * 1024;
/// What the engine lets a paused transfer move (its `PAUSE_TRICKLE_BPS`).
const PAUSE_TRICKLE_BPS: u64 = 10 * 1024;
/// Connections a simulated download reports.
const SIMULATED_CONNECTIONS: u8 = 4;
/// Extraction progress per tick, in percent.
const EXTRACT_STEP: u8 = 2;
const MS_PER_SEC: f64 = 1000.0;
/// The one password the mock's archives open with; any other is wrong and asked again.
const MOCK_ARCHIVE_PASSWORD: &str = "ferrofetch";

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
    /// What `open_file` or `open_folder` was last asked to open (nothing opens here).
    pub last_opened: Option<String>,
    /// How the last `remove` was asked to treat files.
    pub last_remove_mode: Option<RemoveMode>,
    /// Link checks and page scans under way (`grabber.rs`).
    pub checks: Vec<PendingCheck>,
    /// The links of each paste added with "start at once" whose checks are not all
    /// done yet.
    pub auto_start: Vec<Vec<LinkId>>,
    /// Which proxy addresses have a password "stored" (`host:port`). The password itself
    /// goes nowhere: the mock keeps none, as nothing of a secret belongs in the page.
    pub proxy_passwords: HashSet<String>,
    /// The next write or delete in the "credential store" (a login or proxy password)
    /// fails, as a locked password store would. For the debug trigger.
    pub fail_next_secret: bool,
    /// Whether the "password store" answers, as the engine reports it. For the debug
    /// trigger.
    pub secret_store_available: bool,
    /// The next `update_settings` fails (not as stale): its edits are dropped. For the
    /// debug trigger.
    pub fail_next_save: bool,
    /// This many next saves are refused as stale (as if the engine kept changing its
    /// settings), so the page gives up on them. For the debug trigger.
    pub refuse_saves: u32,
    /// Events to send even though the command failed (a refusal's newer settings).
    pub events_after_error: Vec<EngineEvent>,
    /// How often `video_tool_get` succeeded: the first one "downloads", later ones find
    /// the file up to date.
    pub tool_downloads: u32,
    /// The next `video_tool_get` fails as a checksum mismatch. For the debug trigger.
    pub fail_next_tool_get: bool,
}

pub(super) type Outcome = Result<(Value, Vec<EngineEvent>), String>;

pub(super) fn arg<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    let value = args.get(name).cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|_| format!("The argument `{name}` could not be read."))
}

pub(super) fn done(events: Vec<EngineEvent>) -> Outcome {
    Ok((Value::Null, events))
}

pub(super) fn now_secs() -> i64 {
    (js_sys::Date::now() / MS_PER_SEC) as i64
}

impl Model {
    pub fn handle(&mut self, cmd: &str, args: &Value) -> Outcome {
        if let Some(answer) = self.video_tool(cmd, args) {
            return answer;
        }
        match cmd {
            "snapshot" => Ok((
                serde_json::to_value(self.snapshot()).map_err(|e| e.to_string())?,
                Vec::new(),
            )),
            "add_links" => self.add_links(arg(args, "req")?),
            "confirm" => self.confirm(arg(args, "sel")?),
            "scan_page" => self.scan_page(arg(args, "link")?),
            "scan_deeper" => self.scan_deeper(
                arg(args, "link")?,
                arg(args, "depth")?,
                arg(args, "other_sites")?,
            ),
            "cancel_scan" => self.cancel_scan(arg(args, "link")?),
            "download_anyway" => self.download_anyway(arg(args, "link")?),
            "recheck" => self.recheck(arg(args, "sel")?),
            "remove" => {
                // The mock has no files; it only remembers which way it was asked.
                self.last_remove_mode = Some(arg(args, "mode")?);
                self.remove(arg(args, "sel")?)
            }
            "set_enabled" => {
                // Like the engine: disabling a running link stops it and queues it again.
                let enabled: bool = arg(args, "enabled")?;
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| {
                    l.enabled = enabled;
                    if !enabled && l.state == LinkState::Downloading {
                        l.state = LinkState::Queued;
                        l.speed_bps = 0;
                        l.eta_secs = None;
                        l.connections = 0;
                    }
                })
            }
            "set_priority" => {
                let p: Priority = arg(args, "p")?;
                let sel: Selection = arg(args, "sel")?;
                // Like the engine: a selected package gets the package priority (its
                // links keep theirs); a selected link gets the link priority.
                let mut events = self.edit_packages(&sel.packages, |pkg| pkg.priority = p);
                events.extend(self.edit_links(&sel.links, |l| l.priority = p)?.1);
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
                if self.package_index(patch.id).is_none() {
                    return done(Vec::new());
                }
                done(self.edit_packages(&[patch.id], |pkg| apply_package_patch(pkg, &patch)))
            }
            "update_link" => self.update_link(arg(args, "p")?),
            "merge_packages" => self.merge(arg(args, "sel")?, arg(args, "name")?),
            "split_to_new_package" => self.split(arg(args, "links")?, arg(args, "name")?),
            "extract_now" => {
                // Like the engine: the selected packages and those of selected links,
                // in the Downloads list only.
                let sel: Selection = arg(args, "sel")?;
                let mut ids = sel.packages.clone();
                for id in &sel.links {
                    if let Some(link) = self.links.get(id) {
                        ids.push(link.package_id);
                    }
                }
                let ids: Vec<PackageId> = self
                    .packages
                    .iter()
                    .filter(|p| p.list == ListKind::Downloads && ids.contains(&p.id))
                    .map(|p| p.id)
                    .collect();
                done(self.edit_packages(&ids, |pkg| {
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
                // Like the engine: links of the Downloads list start now, whatever the
                // run state, which stays as it is. Finished and running links are left
                // alone.
                let ids: Vec<LinkId> = self
                    .selected_links(&arg(args, "sel")?)
                    .into_iter()
                    .filter(|id| {
                        self.links.get(id).is_some_and(|l| {
                            !matches!(l.state, LinkState::Finished | LinkState::Downloading)
                                && self.list_of(l) == Some(ListKind::Downloads)
                        })
                    })
                    .collect();
                self.edit_links(&ids, |l| l.state = LinkState::Downloading)
            }
            "stop_items" => {
                let ids = self.selected_links(&arg(args, "sel")?);
                // Like the engine: anything still on its way to an end state stops.
                self.edit_links(&ids, |l| {
                    if matches!(
                        l.state,
                        LinkState::Queued
                            | LinkState::Checking
                            | LinkState::Downloading
                            | LinkState::Waiting { .. }
                            | LinkState::NeedsInput { .. }
                    ) {
                        l.state = LinkState::Stopped;
                        l.speed_bps = 0;
                        l.eta_secs = None;
                        l.connections = 0;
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
                    l.connections = 0;
                    l.finished_at = None;
                })
            }
            "retry" => {
                // Like the engine: failed and skipped links are queued again; stopped
                // ones wait for start or force start.
                let ids = self.selected_links(&arg(args, "sel")?);
                self.edit_links(&ids, |l| {
                    if matches!(
                        l.state,
                        LinkState::Failed { .. } | LinkState::Skipped { .. }
                    ) {
                        l.state = LinkState::Queued;
                    }
                })
            }
            "update_settings" => {
                // The engine's rule: only a save based on the current revision is taken;
                // the login list stays the engine's own; values are brought into range
                // with the engine's own function, and a folder that is not a full path
                // keeps the current one.
                let mut new: Settings = arg(args, "s")?;
                if std::mem::take(&mut self.fail_next_save) {
                    return Err("The settings could not be saved (mock failure).".into());
                }
                if self.refuse_saves > 0 {
                    // The engine changed its settings meanwhile (as a learned password
                    // does): the save is refused and the newer settings are reported.
                    self.refuse_saves -= 1;
                    self.refused_saves += 1;
                    self.settings.revision += 1;
                    self.events_after_error
                        .push(EngineEvent::SettingsChanged(Box::new(self.settings.clone())));
                    return Err(SETTINGS_CHANGED_MEANWHILE.into());
                }
                if new.revision != self.settings.revision {
                    self.refused_saves += 1;
                    return Err(SETTINGS_CHANGED_MEANWHILE.into());
                }
                normalize_settings(&mut new);
                if new.general.download_dir.is_empty() {
                    new.general.download_dir = self.settings.general.download_dir.clone();
                }
                new.login_hosts = self.settings.login_hosts.clone();
                new.revision = self.settings.revision + 1;
                // As the engine: passwords no entry uses any more go with the update.
                let stale = stale_proxy_passwords(
                    &self.settings.connection.proxies,
                    &new.connection.proxies,
                );
                self.settings = new;
                let mut events = vec![EngineEvent::SettingsChanged(Box::new(self.settings.clone()))];
                for address in stale {
                    let address = address.to_string();
                    if std::mem::take(&mut self.fail_next_secret) {
                        events.push(EngineEvent::Notice(Notice::Warning {
                            text: format!(
                                "The stored password of the proxy {address} could not be deleted; it stays in the credential store."
                            ),
                        }));
                    } else {
                        self.proxy_passwords.remove(&address);
                    }
                }
                done(events)
            }
            "set_login" => {
                // The engine keeps one entry per host, compared without case or blanks.
                let host = login_host(&arg::<String>(args, "host")?);
                self.secret_store_answers(&format!("login:{host}"), "login")?;
                let user: String = arg(args, "user")?;
                // The password would go to the credential store; the mock keeps none.
                let _: String = arg(args, "password")?;
                match self
                    .settings
                    .login_hosts
                    .iter_mut()
                    .find(|h| login_host(&h.host) == host)
                {
                    Some(existing) => {
                        existing.host = host;
                        existing.username = user;
                    }
                    None => self.settings.login_hosts.push(LoginHost {
                        host,
                        username: user,
                    }),
                }
                self.settings.revision += 1;
                done(vec![EngineEvent::SettingsChanged(Box::new(self.settings.clone()))])
            }
            "remove_login" => {
                let host = login_host(&arg::<String>(args, "host")?);
                self.secret_store_answers(&format!("login:{host}"), "login")?;
                self.settings
                    .login_hosts
                    .retain(|h| login_host(&h.host) != host);
                self.settings.revision += 1;
                done(vec![EngineEvent::SettingsChanged(Box::new(self.settings.clone()))])
            }
            "set_proxy_password" => {
                // As the engine: the address is the trimmed host and the port; `null`
                // deletes. Nothing of the password is kept, and the settings do not change.
                let host: String = arg(args, "host")?;
                let port: u16 = arg(args, "port")?;
                let password: Option<String> = arg(args, "password")?;
                // The engine's address: trimmed host in lower case, and port.
                let address = proxy_address(&host, port)
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                self.secret_store_answers(&format!("proxy:{address}"), "proxy password")?;
                if password.is_some() {
                    self.proxy_passwords.insert(address);
                } else {
                    self.proxy_passwords.remove(&address);
                }
                done(Vec::new())
            }
            "answer_prompt" => self.answer_prompt(arg(args, "id")?, arg(args, "answer")?),
            "app_info" => Ok((
                serde_json::to_value(AppInfo {
                    version: env!("CARGO_PKG_VERSION").into(),
                    data_dir: "(browser mock, nothing is saved)".into(),
                    notices_dir: "C:\\Program Files\\Ferrofetch".into(),
                    // The demo lists and their download folder are Windows paths.
                    path_style: PathStyle::Windows,
                })
                .map_err(|e| e.to_string())?,
                Vec::new(),
            )),
            "open_folder" => {
                let path: String = arg(args, "path")?;
                self.last_opened = Some(path);
                done(Vec::new())
            }
            "open_file" => {
                let id: LinkId = arg(args, "link")?;
                self.last_opened = self.links.get(&id).map(|l| l.name.clone());
                done(Vec::new())
            }
            "pick_folder" => Ok((
                Value::from("C:\\Users\\Public\\Downloads\\Picked"),
                Vec::new(),
            )),
            other => Err(format!("The mock does not answer `{other}`.")),
        }
    }

    /// Fails once after `failNextSecret()`, with the engine's wording: the entry is
    /// named, the password never.
    fn secret_store_answers(&mut self, entry: &str, what: &str) -> Result<(), String> {
        if std::mem::take(&mut self.fail_next_secret) {
            return Err(format!(
                "The {what} could not be changed: entry \"{entry}\": access denied (mock failure)"
            ));
        }
        Ok(())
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
            secret_store_available: self.secret_store_available,
            prompts: self.prompts.clone(),
        }
    }

    /// Adds an empty package to the Downloads list, as the engine keeps one whose links
    /// could not be loaded. For the debug trigger.
    pub fn add_empty_package(&mut self) -> Vec<EngineEvent> {
        let id = PackageId(self.new_id());
        self.packages.push(fixtures::package(
            id,
            ListKind::Downloads,
            "Empty package",
            Vec::new(),
            now_secs(),
        ));
        vec![
            self.packages_event(&[id]),
            self.order_event(ListKind::Downloads),
        ]
    }

    /// The lists as JSON, for checking commands from the console.
    pub fn dump(&self) -> Value {
        let package = |p: &PackageInfo| {
            serde_json::json!({
                "id": p.id.0,
                "name": p.name,
                "list": if p.list == ListKind::Downloads { "downloads" } else { "grabber" },
                "priority": format!("{:?}", p.priority),
                "save_to": p.save_to,
                "comment": p.comment,
                "password": p.archive_password,
                "auto_extract": p.auto_extract,
                "extract": format!("{:?}", p.extract_state),
                "links": p.links.iter().filter_map(|id| self.links.get(id)).map(|l| serde_json::json!({
                    "id": l.id.0,
                    "name": l.name,
                    "state": format!("{:?}", l.state),
                    "availability": format!("{:?}", l.availability),
                    "size": l.size,
                    "enabled": l.enabled,
                    "priority": format!("{:?}", l.priority),
                    "comment": l.comment,
                    "loaded": l.bytes_loaded,
                })).collect::<Vec<_>>(),
            })
        };
        serde_json::json!({
            "packages": self.packages.iter().map(package).collect::<Vec<_>>(),
            "lastOpened": self.last_opened,
            "lastRemoveMode": self.last_remove_mode.map(|m| format!("{m:?}")),
            "runState": format!("{:?}", self.run_state),
            "video": self.settings.video,
        })
    }

    /// One progress step: downloads advance, finish and make room for queued ones;
    /// extraction advances.
    pub fn tick(&mut self, dt: Duration) -> Vec<EngineEvent> {
        let mut events = self.tick_extraction();
        events.extend(self.tick_checks());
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
        EngineEvent::SettingsChanged(Box::new(self.settings.clone()))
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

    pub(super) fn new_id(&mut self) -> u64 {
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

    pub(super) fn package_index(&self, id: PackageId) -> Option<usize> {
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
    pub(super) fn fill_slots(&mut self) -> Vec<EngineEvent> {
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
    pub(super) fn start(&mut self) -> Vec<EngineEvent> {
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

    pub(super) fn links_event(&self, ids: &[LinkId]) -> EngineEvent {
        EngineEvent::LinksUpserted(
            ids.iter()
                .filter_map(|id| self.links.get(id).cloned())
                .collect(),
        )
    }

    pub(super) fn packages_event(&self, ids: &[PackageId]) -> EngineEvent {
        EngineEvent::PackagesUpserted(
            self.packages
                .iter()
                .filter(|p| ids.contains(&p.id))
                .cloned()
                .collect(),
        )
    }

    pub(super) fn order_event(&self, list: ListKind) -> EngineEvent {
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

    /// Like the engine: packages move within their list, links within their package
    /// (or into another with `IntoPackage`); several items keep their order; `Up` and
    /// `Down` move each selected block one place; `Before` names a package.
    fn move_items(&mut self, sel: Selection, to: MoveTarget) -> Outcome {
        if let MoveTarget::IntoPackage { package, index } = to {
            let links = self.expand(&sel);
            return self.move_links_into(links, package, index);
        }
        let step = match to {
            MoveTarget::Top => Step::Top,
            MoveTarget::Bottom => Step::Bottom,
            MoveTarget::Up => Step::Up,
            MoveTarget::Down => Step::Down,
            MoveTarget::Before(anchor) => Step::Before(anchor),
            MoveTarget::IntoPackage { .. } => return done(Vec::new()),
        };
        let mut events = Vec::new();
        let chosen: HashSet<PackageId> = sel.packages.iter().copied().collect();
        for list in [ListKind::Grabber, ListKind::Downloads] {
            let current: Vec<PackageId> = self.list_order(list);
            if !current.iter().any(|p| chosen.contains(p)) {
                continue;
            }
            let reordered = reorder(&current, &chosen, step);
            if reordered != current {
                self.set_list_order(list, &reordered);
                events.push(self.order_event(list));
            }
        }
        if matches!(step, Step::Before(_)) {
            return done(events);
        }
        let link_step = match step {
            Step::Top => Step::Top,
            Step::Bottom => Step::Bottom,
            Step::Up => Step::Up,
            Step::Down | Step::Before(_) => Step::Down,
        };
        let links: HashSet<LinkId> = sel.links.iter().copied().collect();
        let mut touched = Vec::new();
        for pkg in &mut self.packages {
            if !pkg.links.iter().any(|l| links.contains(l)) {
                continue;
            }
            let reordered = reorder(&pkg.links, &links, link_step);
            if reordered != pkg.links {
                pkg.links = reordered;
                touched.push(pkg.id);
            }
        }
        if !touched.is_empty() {
            events.push(self.packages_event(&touched));
        }
        done(events)
    }

    /// The links of the selection in display order, whole packages included.
    pub(super) fn expand(&self, sel: &Selection) -> Vec<LinkId> {
        self.packages
            .iter()
            .flat_map(|p| {
                let whole = sel.packages.contains(&p.id);
                p.links
                    .iter()
                    .copied()
                    .filter(move |l| whole || sel.links.contains(l))
            })
            .collect()
    }

    fn list_order(&self, list: ListKind) -> Vec<PackageId> {
        self.packages
            .iter()
            .filter(|p| p.list == list)
            .map(|p| p.id)
            .collect()
    }

    /// Puts `list`'s packages in `order`, leaving the other list's where they are.
    fn set_list_order(&mut self, list: ListKind, order: &[PackageId]) {
        let mut in_list: HashMap<PackageId, PackageInfo> = HashMap::new();
        let mut slots = Vec::new();
        let mut kept = Vec::new();
        for (i, pkg) in self.packages.drain(..).enumerate() {
            if pkg.list == list {
                slots.push(i);
                in_list.insert(pkg.id, pkg);
                kept.push(None);
            } else {
                kept.push(Some(pkg));
            }
        }
        let mut sorted = order.iter().filter_map(|id| in_list.remove(id));
        self.packages = kept
            .into_iter()
            .map(|slot| slot.or_else(|| sorted.next()))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
    }

    /// Like the engine: `links` (in the order given) go into `target` at `index` among
    /// the links that stay there; packages left empty are removed.
    fn move_links_into(&mut self, links: Vec<LinkId>, target: PackageId, index: usize) -> Outcome {
        if self.package_index(target).is_none() || links.is_empty() {
            return done(Vec::new());
        }
        let moving: HashSet<LinkId> = links.iter().copied().collect();
        let mut touched = vec![target];
        for pkg in &mut self.packages {
            let before = pkg.links.len();
            pkg.links.retain(|id| !moving.contains(id));
            if pkg.links.len() != before {
                touched.push(pkg.id);
            }
        }
        if let Some(i) = self.package_index(target) {
            let at = index.min(self.packages[i].links.len());
            self.packages[i].links.splice(at..at, links.iter().copied());
        }
        for id in &links {
            if let Some(link) = self.links.get_mut(id) {
                link.package_id = target;
            }
        }
        let emptied: Vec<PackageId> = self
            .packages
            .iter()
            .filter(|p| p.links.is_empty())
            .map(|p| p.id)
            .collect();
        self.packages.retain(|p| !emptied.contains(&p.id));
        touched.retain(|id| !emptied.contains(id));
        touched.sort_unstable();
        touched.dedup();
        let mut events = vec![self.packages_event(&touched), self.links_event(&links)];
        if !emptied.is_empty() {
            events.push(EngineEvent::Removed {
                packages: emptied,
                links: Vec::new(),
            });
        }
        done(events)
    }

    /// Like the engine: the packages by their roll-up, and the links inside each, with
    /// the same keys (`ferrofetch_shared::view::sort`); an unknown column does nothing.
    fn sort_list(&mut self, list: ListKind, column: String, ascending: bool) -> Outcome {
        let Some(column) = Column::parse(&column) else {
            return done(Vec::new());
        };
        let links = &self.links;
        let mut keyed: Vec<(PackageId, sort::SortKey)> = self
            .packages
            .iter()
            .filter(|p| p.list == list)
            .map(|p| {
                let of: Vec<&LinkInfo> = p.links.iter().filter_map(|id| links.get(id)).collect();
                (p.id, sort::package_key(p, &of, column))
            })
            .collect();
        keyed.sort_by(|a, b| a.1.compare(&b.1, ascending));
        let order: Vec<PackageId> = keyed.into_iter().map(|(id, _)| id).collect();
        let mut touched = Vec::new();
        for pkg in self.packages.iter_mut().filter(|p| p.list == list) {
            let mut ids: Vec<(LinkId, sort::SortKey)> = pkg
                .links
                .iter()
                .filter_map(|id| links.get(id))
                .map(|l| (l.id, sort::link_key(l, &pkg.save_to, column)))
                .collect();
            ids.sort_by(|a, b| a.1.compare(&b.1, ascending));
            let ids: Vec<LinkId> = ids.into_iter().map(|(id, _)| id).collect();
            if ids != pkg.links {
                pkg.links = ids;
                touched.push(pkg.id);
            }
        }
        let mut events = Vec::new();
        if !touched.is_empty() {
            events.push(self.packages_event(&touched));
        }
        if order != self.list_order(list) {
            self.set_list_order(list, &order);
            events.push(self.order_event(list));
        }
        done(events)
    }

    /// Like the engine: the name is made safe as a file name; a name another file in
    /// the package's folder already has is refused with a warning (the engine finds
    /// that out when it renames the file) and nothing changes.
    fn update_link(&mut self, patch: LinkPatch) -> Outcome {
        let Some(link) = self.links.get(&patch.id) else {
            return done(Vec::new());
        };
        let name = patch.name.as_deref().map(safe_file_name);
        if let Some(name) = &name {
            let package = link.package_id;
            let taken = self.links.values().any(|l| {
                l.id != patch.id && l.package_id == package && l.name.eq_ignore_ascii_case(name)
            });
            if taken {
                return done(vec![EngineEvent::Notice(Notice::Warning {
                    text: format!("\"{name}\" could not be renamed: a file with that name is already in the folder."),
                })]);
            }
        }
        self.edit_links(&[patch.id], |l| {
            if let Some(name) = &name {
                l.name = name.clone();
            }
            if let Some(comment) = &patch.comment {
                l.comment = comment.clone();
            }
        })
    }

    /// Like the engine: all links of the selected packages go into the first of them
    /// in list order, which takes `name` (unless blank); the others are removed.
    fn merge(&mut self, sel: Selection, name: String) -> Outcome {
        let selected: Vec<PackageId> = self
            .packages
            .iter()
            .filter(|p| sel.packages.contains(&p.id))
            .map(|p| p.id)
            .collect();
        let Some((&target, others)) = selected.split_first() else {
            return done(Vec::new());
        };
        let moving: Vec<LinkId> = self
            .packages
            .iter()
            .filter(|p| others.contains(&p.id))
            .flat_map(|p| p.links.clone())
            .collect();
        let end = usize::MAX;
        let mut events = self.move_links_into(moving, target, end)?.1;
        let name = name.trim().to_string();
        if !name.is_empty() {
            events.extend(self.edit_packages(&[target], |p| p.name = name.clone()));
        }
        done(events)
    }

    /// Like the engine: the links (in their current order) go into a new package right
    /// after the first one's package, with its folder, priority and archive settings;
    /// a blank name keeps the old package's name.
    fn split(&mut self, links: Vec<LinkId>, name: String) -> Outcome {
        let links = self.expand(&Selection {
            packages: Vec::new(),
            links,
        });
        let Some(home) = links
            .first()
            .and_then(|id| self.links.get(id))
            .map(|l| l.package_id)
        else {
            return done(Vec::new());
        };
        let Some(at) = self.package_index(home) else {
            return done(Vec::new());
        };
        let source = self.packages[at].clone();
        let id = PackageId(self.new_id());
        let name = match name.trim() {
            "" => source.name.clone(),
            given => given.to_string(),
        };
        let mut package = fixtures::package(id, source.list, &name, Vec::new(), now_secs());
        package.save_to = source.save_to.clone();
        package.priority = source.priority;
        package.archive_password = source.archive_password.clone();
        package.auto_extract = source.auto_extract;
        self.packages.insert(at + 1, package);
        let mut events = self.move_links_into(links, id, 0)?.1;
        events.push(self.order_event(source.list));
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
        // Like the engine: a password is tried on the archive, and a wrong one asks
        // again. The mock's archives open with `MOCK_ARCHIVE_PASSWORD` only.
        if let (PromptKind::ArchivePassword { archive }, PromptAnswer::Password(given)) =
            (&prompt.kind, &answer)
        {
            if given != MOCK_ARCHIVE_PASSWORD {
                let again = UserPrompt {
                    id: self.new_id(),
                    kind: PromptKind::ArchivePassword {
                        archive: archive.clone(),
                    },
                };
                self.prompts.push(again.clone());
                events.push(EngineEvent::Prompt(again));
            }
        }
        done(events)
    }
}

/// Like the engine: a blank name is ignored, a name is trimmed.
fn apply_package_patch(pkg: &mut PackageInfo, patch: &PackagePatch) {
    if let Some(name) = patch
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        pkg.name = name.to_string();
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

/// Where selected items go within one sequence (the engine's `Step`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step<T> {
    Top,
    Bottom,
    Up,
    Down,
    Before(T),
}

/// The engine's reorder: `items` with the `selected` ones moved by `step`, keeping
/// their order. `Up`/`Down` move each selected block one place; a block at the edge
/// stays. `Before` an anchor that is selected or unknown changes nothing.
fn reorder<T: Copy + Eq + Hash>(items: &[T], selected: &HashSet<T>, step: Step<T>) -> Vec<T> {
    let (chosen, rest): (Vec<T>, Vec<T>) = items.iter().partition(|i| selected.contains(i));
    let mut out = items.to_vec();
    match step {
        Step::Top => out = chosen.into_iter().chain(rest).collect(),
        Step::Bottom => out = rest.into_iter().chain(chosen).collect(),
        Step::Up => {
            for i in 1..out.len() {
                if selected.contains(&out[i]) && !selected.contains(&out[i - 1]) {
                    out.swap(i, i - 1);
                }
            }
        }
        Step::Down => {
            for i in (0..out.len().saturating_sub(1)).rev() {
                if selected.contains(&out[i]) && !selected.contains(&out[i + 1]) {
                    out.swap(i, i + 1);
                }
            }
        }
        Step::Before(anchor) => {
            if let Some(at) = rest.iter().position(|i| *i == anchor) {
                out = rest[..at]
                    .iter()
                    .copied()
                    .chain(chosen)
                    .chain(rest[at..].iter().copied())
                    .collect();
            }
        }
    }
    out
}

/// Characters Windows does not allow in a file name.
const FORBIDDEN_NAME_CHARS: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
/// What a name made only of forbidden or blank characters becomes (the engine's
/// fallback).
const FALLBACK_FILE_NAME: &str = "download";

/// A simpler `sanitize_file_name`: forbidden and control characters become `_`, blanks
/// and dots at the ends go.
fn safe_file_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || FORBIDDEN_NAME_CHARS.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = cleaned.trim_matches(' ').trim_end_matches(['.', ' ']);
    if name.is_empty() {
        FALLBACK_FILE_NAME.to_string()
    } else {
        name.to_string()
    }
}

/// Notices on demand, for checking the toast host.
/// A login's host as the engine stores it.
fn login_host(host: &str) -> String {
    host.trim().to_lowercase()
}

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
