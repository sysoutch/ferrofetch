//! Unpacking finished packages: the extraction queue, its one running job, password
//! questions, and how extraction gives way to commands that change a package's files.
//!
//! A package is queued when it is announced finished (`package_finished`) with extraction
//! on globally and for the package, or by `extract_now`. Its archives are found among the
//! files of its finished links when the job first runs. Each archive is unpacked by a
//! file job off the actor (`extract::extract` does the blocking work), which reports back
//! with `Internal::Extracted`; progress arrives as `Internal::ExtractProgress`. A job
//! waiting for a password gives up its slot until the question is answered.
//!
//! A command that changes or deletes the files of a package being unpacked (remove, reset
//! of one of its links, a folder or name change that moves files, a merge or move into
//! another package) first cancels the extraction and holds the package, so the command
//! waits; the hold is released when the cancelled job has stopped.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_shared::{
    EngineEvent, ExtractState, ExtractTarget, LinkId, LinkState, ListKind, MoveTarget, Notice, PackageId,
    PromptAnswer, PromptKind, Selection, UserPrompt,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::actor::Actor;
use super::holds::Touch;
use super::{Command, Internal, Msg};
use crate::constants::{EXTRACT_PARALLEL, PROGRESS_INTERVAL_MS, UNSAFE_NAMES_SHOWN};
use crate::extract::{
    detect_archives, extract, output_name, password_candidates, safe_join, ArchiveSet, ExtractError, ExtractOutcome,
};

/// Percent of a package's extraction at its start.
const NO_PROGRESS: u8 = 0;
/// Whole percent.
const ALL: u64 = 100;
/// Weight of an archive whose volumes' sizes are unknown, so it still counts.
const MIN_WEIGHT: u64 = 1;

/// Extraction work of the engine, kept by the actor.
#[derive(Default)]
pub(super) struct Extractions {
    /// Waiting for a slot, in order.
    queue: VecDeque<Job>,
    /// Running now; at most `EXTRACT_PARALLEL`.
    running: Vec<Run>,
    /// Waiting for the user to give a password, by prompt id.
    asking: BTreeMap<u64, Job>,
    next_run: u64,
}

/// Unpacking one package's archives, one after the other.
struct Job {
    package: PackageId,
    /// Unpack every complete archive, also those already in the package's `extracted`.
    force: bool,
    /// Filled when the job first runs.
    plan: Option<Plan>,
    /// The package was announced finished again while this job ran or waited: look once
    /// more afterwards, for archives that arrived meanwhile.
    again: bool,
}

struct Plan {
    sets: Vec<ArchiveSet>,
    /// Each set's share of the package's work: the bytes of its volumes.
    weights: Vec<u64>,
    /// The set being worked on.
    next: usize,
    /// The user's answer to the password question about `sets[next]`.
    answer: Option<String>,
    /// (archive file name, reason) for every archive that failed.
    failures: Vec<(String, String)>,
}

impl Plan {
    fn archive_name(&self) -> String {
        file_name(&self.sets[self.next].first)
    }

    /// The package's overall percent when the current set is at `percent`.
    fn overall(&self, percent: u8) -> u8 {
        let total: u64 = self.weights.iter().sum::<u64>().max(MIN_WEIGHT);
        let before: u64 = self.weights[..self.next].iter().sum();
        let current = self.weights.get(self.next).copied().unwrap_or(0) * u64::from(percent) / ALL;
        ((before + current).min(total) * ALL / total) as u8
    }
}

struct Run {
    id: u64,
    job: Job,
    cancel: CancellationToken,
    /// Why the engine cancelled it; `None` while it may run to its end.
    stop: Option<Stop>,
    /// The overall percent last shown, and when.
    shown: u8,
    shown_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// A command waits to change the package's files; the package is held until the
    /// job has stopped.
    GiveWay,
    /// The engine shuts down.
    Shutdown,
}

/// What a file job reports about one archive.
pub(crate) struct ExtractReport {
    result: Result<ExtractOutcome, ExtractError>,
    /// Volumes that could not be deleted after unpacking, one line each.
    delete_failures: Vec<String>,
}

impl Actor {
    // ------------------------------------------------------------ entry points

    /// The seam in `package_finished`: queues the package's archives when extraction is
    /// on globally and for the package. Archives already unpacked are skipped when the
    /// job runs.
    pub(super) fn extract_finished(&mut self, package: PackageId) {
        let wanted = self.settings.extraction.enabled
            && self.model.package(package).is_some_and(|p| p.auto_extract);
        if wanted {
            self.queue_extraction(package, false);
        }
    }

    /// `Engine::extract_now`: the selected packages and the packages of the selected
    /// links, in the Downloads list, unpack all their complete archives again.
    pub(super) fn extract_now(&mut self, sel: Selection) {
        let mut packages = self.model.selected_packages(&sel.packages);
        for link in self.model.selected_links(&sel.links) {
            if let Some(l) = self.model.link(link) {
                if !packages.contains(&l.package_id) {
                    packages.push(l.package_id);
                }
            }
        }
        for package in packages {
            if self.model.package(package).is_some_and(|p| p.list == ListKind::Downloads) {
                self.queue_extraction(package, true);
            }
        }
        self.schedule();
    }

    fn queue_extraction(&mut self, package: PackageId, force: bool) {
        let x = &mut self.extractions;
        if let Some(job) = x.queue.iter_mut().find(|j| j.package == package) {
            job.force |= force;
            return;
        }
        // Already at work or asking: whatever arrived meanwhile is looked at afterwards.
        if let Some(run) = x.running.iter_mut().find(|r| r.job.package == package) {
            run.job.again = true;
            return;
        }
        if let Some(job) = x.asking.values_mut().find(|j| j.package == package) {
            job.again = true;
            return;
        }
        x.queue.push_back(Job { package, force, plan: None, again: false });
        self.pump_extractions();
    }

    /// Starts queued jobs while a slot is free. Called from `schedule`, so a job whose
    /// package was held starts once the hold is gone.
    pub(super) fn pump_extractions(&mut self) {
        if self.shutting_down {
            return;
        }
        self.close_orphaned_questions();
        while self.extractions.running.len() < EXTRACT_PARALLEL {
            let free = self.extractions.queue.iter().position(|j| !self.package_busy(j.package));
            let Some(job) = free.and_then(|at| self.extractions.queue.remove(at)) else { break };
            self.begin_job(job);
        }
    }

    /// Whether the package's files are being moved or deleted right now.
    fn package_busy(&self, package: PackageId) -> bool {
        let touch = Touch {
            links: self.model.links_of(package).map(|l| l.id).collect(),
            packages: [package].into_iter().collect(),
        };
        self.holds.blocks(&touch)
    }

    /// A question about a package that is gone has no one to answer it.
    fn close_orphaned_questions(&mut self) {
        let orphaned: Vec<u64> = self
            .extractions
            .asking
            .iter()
            .filter(|(_, j)| self.model.package(j.package).is_none())
            .map(|(id, _)| *id)
            .collect();
        for id in orphaned {
            self.extractions.asking.remove(&id);
            self.emit(EngineEvent::PromptClosed(id));
        }
    }

    // ------------------------------------------------------------ running a job

    fn begin_job(&mut self, mut job: Job) {
        // Removed while it waited: it simply leaves the queue.
        if self.model.package(job.package).is_none() {
            return;
        }
        if job.plan.is_none() {
            let plan = self.plan(&job);
            if plan.sets.is_empty() {
                return self.after_job(job);
            }
            job.plan = Some(plan);
        }
        self.launch(job);
    }

    /// The complete archives among the package's finished files, minus those already
    /// unpacked unless the job is forced.
    fn plan(&self, job: &Job) -> Plan {
        let Some(p) = self.model.package(job.package) else {
            return Plan { sets: Vec::new(), weights: Vec::new(), next: 0, answer: None, failures: Vec::new() };
        };
        let folder = PathBuf::from(&p.save_to);
        let finished: Vec<(PathBuf, u64)> = self
            .model
            .links_of(job.package)
            .filter(|l| l.state == LinkState::Finished)
            .map(|l| (folder.join(&l.name), l.size.unwrap_or(l.bytes_loaded)))
            .collect();
        let files: Vec<PathBuf> = finished.iter().map(|(f, _)| f.clone()).collect();
        let sets: Vec<ArchiveSet> = detect_archives(&files)
            .into_iter()
            .filter(|s| job.force || !p.extracted.contains(&file_name(&s.first)))
            .collect();
        let weights = sets
            .iter()
            .map(|s| {
                let bytes: u64 = s
                    .parts
                    .iter()
                    .filter_map(|part| finished.iter().find(|(f, _)| f == part).map(|(_, size)| *size))
                    .sum();
                bytes.max(MIN_WEIGHT)
            })
            .collect();
        Plan { sets, weights, next: 0, answer: None, failures: Vec::new() }
    }

    /// Unpacks the plan's current archive in a file job, or ends the job when none is left.
    fn launch(&mut self, mut job: Job) {
        // Archives whose folder cannot be made fail at once; the next one is tried.
        while let Some(plan) = job.plan.as_mut() {
            let Some(set) = plan.sets.get(plan.next) else { break };
            if self.model.package(job.package).is_none() || self.target_for(job.package, set).is_some() {
                break;
            }
            let archive = plan.archive_name();
            let reason = "The archive's name gives no usable folder name.".to_string();
            plan.failures.push((archive.clone(), reason.clone()));
            plan.next += 1;
            self.archive_failed(job.package, &archive, &reason);
        }
        let Some(plan) = job.plan.as_ref() else { return };
        if plan.next >= plan.sets.len() {
            return self.finish_job(job);
        }
        let Some(p) = self.model.package(job.package) else { return };
        let set = plan.sets[plan.next].clone();
        let x = &self.settings.extraction;
        let Some(target) = self.target_for(job.package, &set) else { return };
        let passwords = match &plan.answer {
            Some(answer) => vec![answer.clone()],
            None => password_candidates(p.archive_password.as_deref(), &x.passwords),
        };
        let (overwrite, delete) = (x.overwrite, x.delete_archives);
        let shown = plan.overall(NO_PROGRESS);
        self.set_extract_state(job.package, ExtractState::Extracting { percent: shown });

        self.extractions.next_run += 1;
        let id = self.extractions.next_run;
        let cancel = CancellationToken::new();
        let me = self.me.clone();
        let token = cancel.clone();
        self.spawn_file_job(async move {
            let progress = move |percent: u8| {
                if let Some(tx) = me.upgrade() {
                    let _ = tx.send(Msg::Internal(Internal::ExtractProgress { run: id, percent }));
                }
            };
            let result = extract(&set, &target, &passwords, overwrite, progress, token).await;
            // Never after a failure, and never when something was refused: the archive
            // is then the only copy of what was not written.
            let delete_failures = match &result {
                Ok(outcome) if delete && outcome.skipped_unsafe.is_empty() => {
                    let parts = set.parts.clone();
                    tokio::task::spawn_blocking(move || delete_parts(&parts)).await.unwrap_or_default()
                }
                _ => Vec::new(),
            };
            Internal::Extracted { run: id, report: ExtractReport { result, delete_failures } }
        });
        self.extractions.running.push(Run {
            id,
            job,
            cancel,
            stop: None,
            shown,
            shown_at: Instant::now(),
        });
    }

    /// The folder `set` unpacks into: the package folder, or with one folder per archive
    /// the archive's cleaned name joined by `safe_join`, so it is always inside the
    /// package folder. `None` when no such folder name can be made.
    fn target_for(&self, package: PackageId, set: &ArchiveSet) -> Option<PathBuf> {
        let folder = PathBuf::from(&self.model.package(package)?.save_to);
        match self.settings.extraction.target {
            ExtractTarget::SameFolder => Some(folder),
            ExtractTarget::SubfolderPerArchive => safe_join(&folder, &output_name(set)),
        }
    }

    /// Shows the package's overall percent: only when the whole number changed and not
    /// more often than progress is sent for downloads.
    pub(super) fn on_extract_progress(&mut self, run: u64, percent: u8) {
        let Some(r) = self.extractions.running.iter_mut().find(|r| r.id == run) else { return };
        let Some(plan) = r.job.plan.as_ref() else { return };
        let overall = plan.overall(percent);
        let due = r.shown_at.elapsed() >= Duration::from_millis(PROGRESS_INTERVAL_MS);
        if r.stop.is_some() || overall <= r.shown || !due {
            return;
        }
        r.shown = overall;
        r.shown_at = Instant::now();
        let package = r.job.package;
        self.set_extract_state(package, ExtractState::Extracting { percent: overall });
    }

    /// One archive of a running job has ended.
    pub(super) async fn on_extracted(&mut self, run: u64, report: ExtractReport) {
        let Some(at) = self.extractions.running.iter().position(|r| r.id == run) else { return };
        let Run { mut job, stop, .. } = self.extractions.running.remove(at);
        let package = job.package;
        if let Some(stop) = stop {
            // Its files are about to change, or the engine closes: back to idle, and
            // what was unpacked so far stays as it is. An archive that was unpacked in
            // full before the cancel arrived (its volumes may already be deleted) is
            // still recorded, so it is not unpacked again by accident.
            if report.result.is_ok() {
                if let Some(archive) = job.plan.as_ref().map(Plan::archive_name) {
                    self.record_unpacked(package, archive);
                }
            }
            self.set_extract_state(package, ExtractState::Idle);
            if stop == Stop::GiveWay {
                self.holds.release_package(package);
            }
            return self.schedule();
        }
        if self.model.package(package).is_none() {
            return self.schedule();
        }
        let Some(plan) = job.plan.as_mut() else { return self.schedule() };
        let archive = plan.archive_name();
        let answer = plan.answer.take();
        match report.result {
            Ok(outcome) => {
                self.record_unpacked(package, archive.clone());
                if !outcome.skipped_unsafe.is_empty() {
                    let text = self.unsafe_warning(package, &archive, &outcome.skipped_unsafe);
                    self.emit(EngineEvent::Notice(Notice::Warning { text }));
                }
                for text in report.delete_failures {
                    self.emit(EngineEvent::Notice(Notice::Warning { text }));
                }
                if let Some(answer) = answer.filter(|a| outcome.password_used.as_ref() == Some(a)) {
                    self.remember_password(answer).await;
                }
                if let Some(plan) = job.plan.as_mut() {
                    plan.next += 1;
                }
            }
            Err(ExtractError::NeedsPassword | ExtractError::WrongPassword) => {
                self.ask_archive_password(job, archive);
                return self.schedule();
            }
            Err(ExtractError::Cancelled) => {
                // Not cancelled by the engine: nothing is running any more, so idle.
                self.set_extract_state(package, ExtractState::Idle);
                return self.schedule();
            }
            Err(e) => {
                let reason = e.to_string();
                self.archive_failed(package, &archive, &reason);
                if let Some(plan) = job.plan.as_mut() {
                    plan.failures.push((archive, reason));
                    plan.next += 1;
                }
            }
        }
        self.launch(job);
        self.schedule();
    }

    /// Every archive of the job has been tried: `Done` when all succeeded, else `Failed`.
    fn finish_job(&mut self, job: Job) {
        let Some(plan) = job.plan.as_ref() else { return self.after_job(job) };
        let state = match plan.failures.as_slice() {
            [] => ExtractState::Done,
            [(archive, reason)] => ExtractState::Failed { reason: format!("{archive}: {reason}") },
            [(archive, reason), ..] => ExtractState::Failed {
                reason: format!("{} archives could not be unpacked; {archive}: {reason}", plan.failures.len()),
            },
        };
        self.set_extract_state(job.package, state);
        self.after_job(job);
    }

    /// A job is over; if the package was announced again meanwhile, look once more.
    fn after_job(&mut self, job: Job) {
        if job.again && self.model.package(job.package).is_some() {
            self.extractions.queue.push_back(Job { package: job.package, force: false, plan: None, again: false });
        }
    }

    /// Adds `archive` (its first volume's file name) to the package's unpacked archives.
    fn record_unpacked(&mut self, package: PackageId, archive: String) {
        let Some(p) = self.model.package_mut(package) else { return };
        if !p.extracted.contains(&archive) {
            p.extracted.push(archive);
            self.touch_package(package);
        }
    }

    fn set_extract_state(&mut self, package: PackageId, state: ExtractState) {
        let Some(p) = self.model.package_mut(package) else { return };
        if p.extract_state != state {
            p.extract_state = state;
            self.touch_package(package);
        }
    }

    fn archive_failed(&mut self, package: PackageId, archive: &str, reason: &str) {
        let name = self.model.package(package).map(|p| p.name.clone()).unwrap_or_default();
        let text = format!("{name}: {archive} could not be unpacked. {reason}");
        self.emit(EngineEvent::Notice(Notice::Warning { text }));
    }

    /// One line for all entries of an archive that were not written as unsafe.
    fn unsafe_warning(&self, package: PackageId, archive: &str, names: &[String]) -> String {
        let name = self.model.package(package).map(|p| p.name.clone()).unwrap_or_default();
        let shown: Vec<&str> = names.iter().take(UNSAFE_NAMES_SHOWN).map(String::as_str).collect();
        let more = if names.len() > UNSAFE_NAMES_SHOWN { ", …" } else { "" };
        format!(
            "{name}: {} entries of {archive} were not unpacked because their names would leave the folder, \
             are reserved on Windows or are links ({}{more}).",
            names.len(),
            shown.join(", ")
        )
    }

    // ------------------------------------------------------------ passwords

    fn ask_archive_password(&mut self, job: Job, archive: String) {
        let id = self.next_prompt;
        self.next_prompt += 1;
        let package = job.package;
        self.extractions.asking.insert(id, job);
        self.set_extract_state(package, ExtractState::NeedsPassword { prompt_id: id });
        self.emit(EngineEvent::Prompt(UserPrompt { id, kind: PromptKind::ArchivePassword { archive } }));
    }

    /// Takes the answer when `id` is a password question about an archive; gives the
    /// answer back otherwise. A password is tried on the archive (a wrong one asks
    /// again); anything else ends that archive as failed and the job goes on.
    pub(super) fn answer_archive_prompt(&mut self, id: u64, answer: PromptAnswer) -> Option<PromptAnswer> {
        let Some(mut job) = self.extractions.asking.remove(&id) else { return Some(answer) };
        let package = job.package;
        if let Some(plan) = job.plan.as_mut() {
            match answer {
                PromptAnswer::Password(password) => plan.answer = Some(password),
                _ => {
                    let archive = plan.archive_name();
                    let reason = "A password is needed and none was given.".to_string();
                    plan.failures.push((archive.clone(), reason.clone()));
                    plan.answer = None;
                    plan.next += 1;
                    self.archive_failed(package, &archive, &reason);
                }
            }
        }
        // Idle until the job has a slot again (at once, unless another runs).
        self.set_extract_state(package, ExtractState::Idle);
        self.extractions.queue.push_front(job);
        self.emit(EngineEvent::PromptClosed(id));
        self.schedule();
        None
    }

    /// A password the user typed that opened an archive joins the saved list.
    async fn remember_password(&mut self, password: String) {
        if self.settings.extraction.passwords.contains(&password) {
            return;
        }
        let mut settings = (*self.settings).clone();
        settings.extraction.passwords.push(password);
        self.settings = Arc::new(settings);
        self.save_settings_file().await;
        self.emit(EngineEvent::SettingsChanged((*self.settings).clone()));
    }

    // ------------------------------------------------------------ giving way

    /// Before `cmd` runs (or waits): if it changes or deletes files of packages being
    /// unpacked, their extraction is cancelled and the package held until it has
    /// stopped, so the command waits for that; their password questions are withdrawn.
    /// A package removed as a whole also leaves the queue.
    pub(super) fn yield_extractions(&mut self, cmd: &Command) {
        let m = &self.model;
        let packages_of = |links: Vec<LinkId>| -> Vec<PackageId> {
            let mut out: Vec<PackageId> = links.iter().filter_map(|l| m.link(*l)).map(|l| l.package_id).collect();
            out.sort();
            out.dedup();
            out
        };
        let (packages, removed): (Vec<PackageId>, Vec<PackageId>) = match cmd {
            Command::Remove(sel, ..) => {
                let links = m.expand(sel);
                let mut packages = packages_of(links.clone());
                packages.extend(m.selected_packages(&sel.packages));
                packages.sort();
                packages.dedup();
                let whole = packages
                    .iter()
                    .copied()
                    .filter(|p| sel.packages.contains(p) || m.links_of(*p).all(|l| links.contains(&l.id)))
                    .collect();
                (packages, whole)
            }
            Command::Reset(sel, _) => (packages_of(m.expand(sel)), Vec::new()),
            Command::UpdatePackage(patch, _) => {
                let moves = match (&patch.save_to, m.package(patch.id)) {
                    (Some(to), Some(p)) => *to != p.save_to,
                    _ => false,
                };
                (if moves { vec![patch.id] } else { Vec::new() }, Vec::new())
            }
            Command::UpdateLink(patch, _) if patch.name.is_some() => (packages_of(vec![patch.id]), Vec::new()),
            Command::Move(sel, MoveTarget::IntoPackage { package, .. }, _) => {
                let mut packages = packages_of(m.expand(sel));
                packages.push(*package);
                (packages, Vec::new())
            }
            Command::Merge(sel, ..) => (m.selected_packages(&sel.packages), Vec::new()),
            _ => return,
        };
        for package in packages {
            self.give_way(package, removed.contains(&package));
        }
    }

    fn give_way(&mut self, package: PackageId, removed: bool) {
        let mut hold = false;
        for run in self.extractions.running.iter_mut().filter(|r| r.job.package == package) {
            // Also one cancelled for the shutdown: a command run during the shutdown
            // drain still waits until it has stopped.
            if run.stop != Some(Stop::GiveWay) {
                run.stop = Some(Stop::GiveWay);
                run.cancel.cancel();
                hold = true;
            }
        }
        if hold {
            self.holds.hold_package(package);
        }
        let asked: Vec<u64> =
            self.extractions.asking.iter().filter(|(_, j)| j.package == package).map(|(id, _)| *id).collect();
        for id in asked {
            self.extractions.asking.remove(&id);
            self.set_extract_state(package, ExtractState::Idle);
            self.emit(EngineEvent::PromptClosed(id));
        }
        if removed {
            self.extractions.queue.retain(|j| j.package != package);
        }
    }

    /// Shutdown: nothing new starts, questions are withdrawn, and running extractions
    /// are cancelled; their reports (read by the shutdown loop) leave the packages idle.
    pub(super) fn stop_extractions(&mut self) {
        self.extractions.queue.clear();
        for run in &mut self.extractions.running {
            // A job already giving way keeps that reason, so its hold is released.
            run.stop.get_or_insert(Stop::Shutdown);
            run.cancel.cancel();
        }
        for (id, job) in std::mem::take(&mut self.extractions.asking) {
            self.set_extract_state(job.package, ExtractState::Idle);
            self.emit(EngineEvent::PromptClosed(id));
        }
    }

    /// A reset link's file will be downloaded again: the archives it is part of are no
    /// longer unpacked, so the next completion unpacks them again, and the package's
    /// finished extraction state goes back to idle.
    pub(super) fn forget_unpacked(&mut self, link: LinkId) {
        let Some(l) = self.model.link(link) else { return };
        let package = l.package_id;
        let Some(p) = self.model.package(package) else { return };
        if p.extracted.is_empty() {
            return;
        }
        let folder = PathBuf::from(&p.save_to);
        let own = folder.join(&l.name);
        let files: Vec<PathBuf> = self.model.links_of(package).map(|x| folder.join(&x.name)).collect();
        let mut forget: Vec<String> = detect_archives(&files)
            .into_iter()
            .filter(|s| s.parts.contains(&own))
            .map(|s| file_name(&s.first))
            .collect();
        forget.push(l.name.clone());
        let Some(p) = self.model.package_mut(package) else { return };
        let before = p.extracted.len();
        p.extracted.retain(|name| !forget.contains(name));
        if p.extracted.len() != before {
            // `Done` or `Failed` described files that are going away.
            if matches!(p.extract_state, ExtractState::Done | ExtractState::Failed { .. }) {
                p.extract_state = ExtractState::Idle;
            }
            self.touch_package(package);
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Deletes every volume; a volume already gone is fine. Returns one line per failure.
fn delete_parts(parts: &[PathBuf]) -> Vec<String> {
    parts
        .iter()
        .filter_map(|part| match std::fs::remove_file(part) {
            Ok(()) => None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(format!("The unpacked archive {} could not be deleted: {e}", part.display())),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(weights: &[u64], next: usize) -> Plan {
        let set = ArchiveSet { kind: crate::extract::ArchiveKind::Zip, first: "a.zip".into(), parts: vec![] };
        Plan {
            sets: vec![set; weights.len()],
            weights: weights.to_vec(),
            next,
            answer: None,
            failures: Vec::new(),
        }
    }

    #[test]
    fn overall_progress_weighs_archives_by_size() {
        assert_eq!(plan(&[100, 300], 0).overall(0), 0);
        assert_eq!(plan(&[100, 300], 0).overall(100), 25);
        assert_eq!(plan(&[100, 300], 1).overall(0), 25);
        assert_eq!(plan(&[100, 300], 1).overall(50), 62);
        assert_eq!(plan(&[100, 300], 1).overall(100), 100);
        // Unknown sizes still count.
        assert_eq!(plan(&[MIN_WEIGHT, MIN_WEIGHT], 1).overall(0), 50);
    }
}
