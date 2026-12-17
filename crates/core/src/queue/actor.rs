//! The engine task: owns the model, runs the message loop, starts transfers and settles
//! how they end. Other files of this folder add the actions as further `impl Actor` blocks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrofetch_shared::{
    Checksum, EngineEvent, LinkId, LinkInfo, LinkState, ListKind, Notice, PackageId, RunState,
    Settings, Snapshot, UserPrompt,
};
use tokio::sync::mpsc::{UnboundedReceiver, WeakUnboundedSender};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{interval, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::checksums::Verifications;
use super::dirty::Dirty;
use super::extraction::Extractions;
use super::grabber::GrabberState;
use super::holds::{self, Holds, Touch};
use super::relocate::PendingMove;
use super::progress::{self, LinkProgress, SpeedMeter};
use super::prompts::OpenPrompt;
use super::scheduler::{self, Busy, Limits};
use super::transfer::{self, ExistsChoice, Job};
use super::{Clients, Command, Internal, Model, Msg, Outcome, Persist, Reply};
use crate::constants::{
    COUNTDOWN_INTERVAL_MS, PROGRESS_INTERVAL_MS, SHUTDOWN_SAVE_RETRIES, SHUTDOWN_SAVE_RETRY_PAUSE_MS,
    STORE_FLUSH_MS, TOOL_MIN_RATE_BPS,
};
use crate::events::{EventBus, Feed};
use crate::links::strip_url_credentials;
use crate::plugins::Registry;
use crate::storage::SecretStore;
use crate::throttle::Limiter;
use crate::transfer::RetryPolicy;

/// Why the engine cancelled a run, which decides what its end report may still change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    /// Global stop: the link is back to `Queued`.
    Requeue,
    /// Stopped by hand: the link is `Stopped`.
    Stop,
    /// Reset or removed: the report changes nothing.
    Discard,
}

pub(super) struct Running {
    pub run: u64,
    pub host: String,
    pub target: PathBuf,
    pub cancel: CancellationToken,
    pub progress: Arc<LinkProgress>,
    pub meter: SpeedMeter,
    pub intent: Option<Intent>,
    /// The checksum the run verifies against; one learned later is checked at its end.
    pub expected: Option<Checksum>,
    /// Closes when the transfer task is gone (its sender is dropped).
    pub ended: watch::Receiver<()>,
}

/// A link counting down to its next retry.
pub(super) struct Waiting {
    pub run: u64,
    pub until: Instant,
}

/// Everything `Engine::open` prepares for the actor.
pub(crate) struct ActorParts {
    pub model: Model,
    pub settings: Settings,
    pub data_dir: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub retry_base_ms: Option<u64>,
    pub registry: Arc<Registry>,
    pub limiter: Arc<Limiter>,
    pub clients: Arc<Clients>,
    pub bus: EventBus,
    pub persist: Arc<Persist>,
    pub tasks: Arc<Mutex<JoinSet<()>>>,
    pub me: WeakUnboundedSender<Msg>,
    pub warnings: Vec<String>,
}

pub(crate) struct Actor {
    pub(super) model: Model,
    pub(super) settings: Arc<Settings>,
    pub(super) data_dir: PathBuf,
    pub(super) secrets: Arc<dyn SecretStore>,
    retry_base_ms: Option<u64>,
    /// Host plugins: each run asks the link's plugin what to download, and the
    /// scheduler applies the plugin's limits for the host.
    pub(super) registry: Arc<Registry>,
    /// Link checks and page scans running for the Grabber, and the pastes they belong to.
    pub(super) grabber: GrabberState,
    /// Checksum files being read and files being verified after their download.
    pub(super) verifications: Verifications,
    /// Packages waiting to be unpacked, being unpacked, or waiting for a password.
    pub(super) extractions: Extractions,
    pub(super) run_state: RunState,
    /// Whether this run started anything, so stopping on an empty queue is not
    /// announced as "all finished".
    pub(super) started_any: bool,
    pub(super) running: HashMap<LinkId, Running>,
    /// Links and packages whose files are being moved or deleted: nothing starts them,
    /// and commands touching them wait in `parked`.
    pub(super) holds: Holds,
    parked: Vec<(Touch, Command)>,
    /// Location changes in progress, by job number.
    pub(super) moves: HashMap<u64, PendingMove>,
    pub(super) next_move: u64,
    /// One receiver per file job still running; closes when the job is done.
    file_jobs: Vec<watch::Receiver<()>>,
    /// Set on shutdown: copies across volumes stop between blocks.
    pub(super) file_cancel: Arc<AtomicBool>,
    pub(super) shutting_down: bool,
    pub(super) waiting: HashMap<LinkId, Waiting>,
    /// Attempt number the next run of a link continues with, after a retry wait.
    pub(super) retry_attempt: HashMap<LinkId, u32>,
    /// The user's answer to a "file exists" question. Like `host_answer` it belongs to
    /// the link, not to one run: it holds until the link is finished, failed or skipped
    /// (`settle`), stopped by hand, reset, removed or moved to another place.
    pub(super) exists_answer: HashMap<LinkId, ExistsChoice>,
    /// The user's answer to a host plugin's question. It belongs to the link, not to one
    /// run: every resolve gets it until the link is finished, failed or skipped (`settle`),
    /// stopped by hand, reset or removed, or the plugin asks again and the new answer
    /// replaces it. A global stop or a file move keeps it, so an interruption never
    /// makes the user answer twice.
    pub(super) host_answer: HashMap<LinkId, String>,
    /// Packages whose completeness the command or report being handled may have
    /// changed, in the order they were named. Judged once each when it is done (see
    /// `judge_affected`), never in the middle of it.
    affected: Vec<PackageId>,
    /// Open prompts, each with the link it is about.
    pub(super) prompts: BTreeMap<u64, OpenPrompt>,
    /// Every question sent out and not yet closed, as it was sent, for the snapshot.
    /// Kept by `emit` from the `Prompt` and `PromptClosed` events themselves, so each
    /// kind of question (file exists, host plugin, archive password) is covered.
    asked: BTreeMap<u64, UserPrompt>,
    pub(super) next_prompt: u64,
    next_run: u64,
    pub(super) limiter: Arc<Limiter>,
    /// The speed a tool download may use (`tool_rate`), watched by the running ones:
    /// a tool takes its limit only when started, so a change restarts it.
    tool_rate: watch::Sender<Option<u64>>,
    pub(super) clients: Arc<Clients>,
    bus: EventBus,
    feed: Feed,
    dirty: Dirty,
    persist: Arc<Persist>,
    tasks: Arc<Mutex<JoinSet<()>>>,
    pub(super) me: WeakUnboundedSender<Msg>,
    pub(super) warnings: Vec<String>,
    /// Why the password store cannot be reached, while it cannot.
    pub(super) secret_store_problem: Option<String>,
}

/// What the loop does after a message.
enum Flow {
    Continue,
    /// Shut down, then answer this caller (none when every handle is gone).
    Exit(Option<Reply>),
}

/// Prompt ids start here and count up.
const FIRST_PROMPT_ID: u64 = 1;

impl Actor {
    pub fn new(parts: ActorParts) -> Actor {
        // Plugins that read settings (which hosts are video sites) know them before the
        // first link is looked at.
        parts.registry.settings_changed(&parts.settings);
        let mut actor = Actor {
            grabber: GrabberState::new(&parts.settings),
            verifications: Verifications::default(),
            extractions: Extractions::default(),
            model: parts.model,
            settings: Arc::new(parts.settings),
            data_dir: parts.data_dir,
            secrets: parts.secrets,
            retry_base_ms: parts.retry_base_ms,
            registry: parts.registry,
            run_state: RunState::Stopped,
            started_any: false,
            running: HashMap::new(),
            holds: Holds::default(),
            parked: Vec::new(),
            moves: HashMap::new(),
            next_move: 0,
            file_jobs: Vec::new(),
            file_cancel: Arc::new(AtomicBool::new(false)),
            shutting_down: false,
            waiting: HashMap::new(),
            retry_attempt: HashMap::new(),
            exists_answer: HashMap::new(),
            host_answer: HashMap::new(),
            affected: Vec::new(),
            prompts: BTreeMap::new(),
            asked: BTreeMap::new(),
            next_prompt: FIRST_PROMPT_ID,
            next_run: 0,
            limiter: parts.limiter,
            tool_rate: watch::Sender::new(None),
            clients: parts.clients,
            bus: parts.bus,
            feed: Feed::default(),
            dirty: Dirty::default(),
            persist: parts.persist,
            tasks: parts.tasks,
            me: parts.me,
            warnings: parts.warnings,
            secret_store_problem: None,
        };
        actor.apply_speed_limit();
        actor.resolve_stored_folders();
        actor
    }

    /// The loop: one message or timer at a time, then everything it changed goes out as
    /// events and (unless it was only progress) to the database.
    pub async fn run(mut self, mut rx: UnboundedReceiver<Msg>) {
        let mut progress = ticker(PROGRESS_INTERVAL_MS);
        let mut flush = ticker(STORE_FLUSH_MS);
        let mut countdown = ticker(COUNTDOWN_INTERVAL_MS);
        self.probe_secret_store();
        self.recheck_unknown();
        loop {
            let flow = tokio::select! {
                msg = rx.recv() => match msg {
                    Some(msg) => self.handle(msg).await,
                    // Every `Engine` handle is gone: wind down as a shutdown would.
                    None => Flow::Exit(None),
                },
                _ = progress.tick() => {
                    self.progress_tick();
                    Flow::Continue
                }
                _ = flush.tick() => {
                    self.save_now();
                    Flow::Continue
                }
                _ = countdown.tick() => {
                    self.countdown();
                    Flow::Continue
                }
            };
            self.publish();
            if let Flow::Exit(reply) = flow {
                self.shutdown(&mut rx).await;
                if let Some(reply) = reply {
                    let _ = reply.send(());
                }
                break;
            }
        }
    }

    async fn handle(&mut self, msg: Msg) -> Flow {
        match msg {
            Msg::Command(Command::Shutdown(reply)) => return Flow::Exit(Some(reply)),
            Msg::Command(cmd) => {
                // An extraction of what the command changes stops first; the command
                // then waits for it like for any file work.
                self.yield_extractions(&cmd);
                let prompt_link = match &cmd {
                    Command::AnswerPrompt(id, ..) => self.prompts.get(id).map(|p| p.link),
                    _ => None,
                };
                match holds::touches(&cmd, &self.model, prompt_link) {
                    // Waits for the file work on what it touches, and behind any earlier
                    // waiting command about the same items, so their order holds.
                    Some(t) if self.holds.blocks(&t) || self.parked.iter().any(|(p, _)| p.overlaps(&t)) => {
                        self.parked.push((t, cmd))
                    }
                    _ => self.command(cmd).await,
                }
            }
            Msg::Internal(internal) => {
                self.internal(internal).await;
                self.unpark().await;
            }
        }
        Flow::Continue
    }

    async fn internal(&mut self, msg: Internal) {
        match msg {
            Internal::Renamed { link, run, name } => self.on_renamed(link, run, name),
            Internal::Ended { link, run, outcome } => self.on_ended(link, run, outcome),
            Internal::WaitOver { link, run } => self.on_wait_over(link, run),
            Internal::Cleaned { release, failed, reply } => self.on_cleaned(release, failed, reply),
            Internal::ReadyToMove { job } => self.on_ready_to_move(job),
            Internal::Relocated { job, result } => self.on_relocated(job, result),
            Internal::Checked(reports) => self.on_checked(reports),
            Internal::Warned(text) => self.emit(EngineEvent::Notice(Notice::Warning { text })),
            Internal::SecretStore { problem } => self.on_secret_store(problem),
            Internal::Scanned { link, gen, found } => self.on_scanned(link, gen, found),
            Internal::Expanded { link, gen, found } => self.on_expanded(link, gen, found),
            Internal::DeepPage { link, gen, page, files, progress } => {
                self.on_deep_page(link, gen, page, files, progress)
            }
            Internal::DeepScanned { link, gen, result } => self.on_deep_scanned(link, gen, result),
            Internal::ChecksumFile { link, token, text } => self.on_checksum_file(link, token, text),
            Internal::Verified { link, token, outcome } => self.on_verified(link, token, outcome),
            Internal::ExtractProgress { run, percent } => self.on_extract_progress(run, percent),
            Internal::Extracted { run, report } => self.on_extracted(run, report).await,
        }
    }

    /// Whether a command waiting for file work touches `package`.
    pub(super) fn waits_on_package(&self, package: PackageId) -> bool {
        self.parked.iter().any(|(t, _)| t.packages.contains(&package))
    }

    /// Runs the waiting commands that are free now, in the order they came.
    async fn unpark(&mut self) {
        if self.parked.is_empty() {
            return;
        }
        let parked = std::mem::take(&mut self.parked);
        for (touch, cmd) in parked {
            self.yield_extractions(&cmd);
            let behind = self.parked.iter().any(|(p, _)| p.overlaps(&touch));
            if self.holds.blocks(&touch) || behind {
                self.parked.push((touch, cmd));
            } else {
                self.command(cmd).await;
            }
        }
    }

    async fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Snapshot(reply) => {
                let _ = reply.send(self.snapshot());
            }
            Command::AddLinks(req, reply) => {
                let result = self.add_links(req);
                self.publish();
                let _ = reply.send(result);
            }
            Command::Confirm(sel, reply) => {
                self.confirm(sel);
                self.reply(reply);
            }
            Command::Start(reply) => {
                self.start();
                self.reply(reply);
            }
            Command::Stop(reply) => self.stop(reply),
            Command::SetPaused(paused, reply) => {
                self.set_paused(paused);
                self.reply(reply);
            }
            Command::StopAfterCurrent(on, reply) => {
                self.stop_after_current(on);
                self.reply(reply);
            }
            Command::ForceStart(sel, reply) => {
                self.force_start(sel);
                self.reply(reply);
            }
            Command::StopItems(sel, reply) => self.stop_items(sel, reply),
            Command::Reset(sel, reply) => self.reset(sel, reply),
            Command::Retry(sel, reply) => {
                self.retry(sel);
                self.reply(reply);
            }
            Command::Remove(sel, mode, reply) => self.remove(sel, mode, reply),
            Command::SetEnabled(sel, on, reply) => self.set_enabled(sel, on, reply),
            Command::SetPriority(sel, p, reply) => {
                self.set_priority(sel, p);
                self.reply(reply);
            }
            Command::Move(sel, to, reply) => self.move_items(sel, to, reply),
            Command::Sort(list, column, ascending, reply) => {
                self.sort_list(list, &column, ascending);
                self.reply(reply);
            }
            Command::UpdatePackage(patch, reply) => self.update_package(patch, reply),
            Command::UpdateLink(patch, reply) => self.update_link(patch, reply),
            Command::Merge(sel, name, reply) => self.merge_packages(sel, name, reply),
            Command::Split(links, name, reply) => self.split_to_new_package(links, name, reply),
            Command::UpdateSettings(s, reply) => {
                let result = self.update_settings(*s).await;
                self.publish();
                let _ = reply.send(result);
            }
            Command::SetLogin { host, user, password, reply } => {
                let result = self.set_login(host, user, password).await;
                self.publish();
                let _ = reply.send(result);
            }
            Command::RemoveLogin(host, reply) => {
                let result = self.remove_login(host).await;
                self.publish();
                let _ = reply.send(result);
            }
            Command::SetProxyPassword { host, port, password, reply } => {
                let result = self.set_proxy_password(host, port, password).await;
                self.publish();
                let _ = reply.send(result);
            }
            Command::AnswerPrompt(id, answer, reply) => {
                self.answer_prompt(id, answer);
                self.reply(reply);
            }
            Command::ScanPage(link, reply) => {
                self.scan_page(link);
                self.reply(reply);
            }
            Command::ScanDeeper(link, depth, other_sites, reply) => {
                self.scan_deeper(link, depth, other_sites);
                self.reply(reply);
            }
            Command::CancelScan(link, reply) => {
                self.cancel_scan(link);
                self.reply(reply);
            }
            Command::DownloadAnyway(link, reply) => {
                self.download_anyway(link);
                self.reply(reply);
            }
            Command::Recheck(sel, reply) => {
                self.recheck(sel);
                self.reply(reply);
            }
            Command::ExtractNow(sel, reply) => {
                self.extract_now(sel);
                self.reply(reply);
            }
            // Handled by the loop before any command is run.
            Command::Shutdown(reply) => drop(reply),
        }
    }

    /// Answers a caller after the events of what it asked for are out, so a call that
    /// returns has also been announced.
    pub(super) fn reply(&mut self, reply: Reply) {
        self.publish();
        let _ = reply.send(());
    }

    // ------------------------------------------------------------ change bookkeeping

    pub(super) fn touch_link(&mut self, id: LinkId) {
        self.feed.link(id);
        self.dirty.link(id);
    }

    /// The link changed only in what is never stored (a deep scan's progress): it is
    /// announced, not saved.
    pub(super) fn show_link(&mut self, id: LinkId) {
        self.feed.link(id);
    }

    pub(super) fn touch_package(&mut self, id: PackageId) {
        self.feed.package(id);
        self.dirty.package(id);
    }

    /// The list's package order changed.
    pub(super) fn touch_list(&mut self, list: ListKind) {
        self.feed.reordered(list);
        self.dirty.list(list);
    }

    pub(super) fn forget_link(&mut self, id: LinkId) {
        self.feed.removed_link(id);
        self.dirty.removed_link(id);
    }

    pub(super) fn forget_package(&mut self, id: PackageId) {
        self.feed.removed_package(id);
        self.dirty.removed_package(id);
    }

    /// Sends `event` after the list changes made before it, so subscribers see the state
    /// an event refers to before the event itself.
    pub(super) fn emit(&mut self, event: EngineEvent) {
        let event = without_logins(event);
        match &event {
            EngineEvent::Prompt(prompt) => {
                self.asked.insert(prompt.id, prompt.clone());
            }
            EngineEvent::PromptClosed(id) => {
                self.asked.remove(id);
            }
            _ => {}
        }
        self.publish_feed();
        self.bus.send(event);
    }

    fn publish_feed(&mut self) {
        if !self.feed.is_empty() {
            for event in self.feed.take(&self.model) {
                self.bus.send(event);
            }
        }
    }

    /// Every reply and every turn of the loop passes through here, so no command or
    /// report can leave its packages unjudged, and an announcement is saved in the same
    /// batch as the change that caused it.
    pub(super) fn publish(&mut self) {
        self.judge_affected();
        // A command that ran without a `schedule` can have freed a package whose
        // extraction gave way to it.
        self.pump_extractions();
        self.publish_feed();
        if self.dirty.urgent {
            self.save_now();
        }
    }

    fn save_now(&mut self) {
        self.take_back_failed_saves();
        if !self.dirty.is_empty() {
            self.persist.save(self.dirty.take(&self.model));
        }
    }

    /// Marks what a failed save named as changed again, and tells the user the one time
    /// saving starts to fail (the snapshot's warning lasts until a save works again).
    fn take_back_failed_saves(&mut self) {
        let report = self.persist.take_report();
        for unsaved in report.unsaved {
            self.dirty.put_back(unsaved);
        }
        if let Some(text) = report.started_failing {
            self.emit(EngineEvent::Notice(Notice::Warning { text }));
        }
    }

    /// The last saves before the database closes: everything pending is written, and
    /// what fails is tried again a few times, since nothing can write it afterwards.
    async fn save_before_closing(&mut self) {
        for attempt in 0..=SHUTDOWN_SAVE_RETRIES {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(SHUTDOWN_SAVE_RETRY_PAUSE_MS)).await;
            }
            self.save_now();
            self.persist.settled().await;
            self.take_back_failed_saves();
            if self.dirty.is_empty() {
                break;
            }
        }
    }

    /// Runs file work (deleting, moving) whose report the engine must see even while it
    /// shuts down: the job keeps the channel open until it has reported, and shutdown
    /// waits for every job still running.
    pub(super) fn spawn_file_job(
        &mut self,
        work: impl std::future::Future<Output = Internal> + Send + 'static,
    ) {
        let (done, running) = watch::channel(());
        // Receivers of finished jobs report their sender gone.
        self.file_jobs.retain(|r| r.has_changed().is_ok());
        self.file_jobs.push(running);
        let tx = self.me.upgrade();
        self.spawn(async move {
            let report = work.await;
            if let Some(tx) = tx {
                let _ = tx.send(Msg::Internal(report));
            }
            drop(done);
        });
    }

    pub(super) fn spawn(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        // Finished tasks stay in the set until reaped.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let (packages, links) = self.model.snapshot();
        let mut warnings = self.warnings.clone();
        if let Some(e) = self.persist.last_error() {
            warnings.push(e);
        }
        warnings.extend(self.secret_store_problem.clone());
        Snapshot {
            packages,
            links,
            run_state: self.run_state,
            settings: (*self.settings).clone(),
            warnings,
            secret_store_available: self.secret_store_problem.is_none(),
            // Only questions still waiting on an answer; the map is in id order.
            prompts: self
                .asked
                .values()
                .filter(|p| self.prompts.contains_key(&p.id) || self.extractions.is_asking(p.id))
                .cloned()
                .collect(),
        }
    }

    pub(super) fn warn(&mut self, message: String) {
        let message = strip_url_credentials(&message);
        if !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    // ------------------------------------------------------------ run state and slots

    pub(super) fn set_run_state(&mut self, state: RunState) {
        if self.run_state == state {
            return;
        }
        self.run_state = state;
        self.limiter.set_paused(state == RunState::Paused);
        self.emit(EngineEvent::RunStateChanged(state));
    }

    pub(super) fn apply_speed_limit(&self) {
        let g = &self.settings.general;
        let limit = g.speed_limit_bps.filter(|bps| g.speed_limit_enabled && *bps > 0);
        self.limiter.set_limit(limit);
        // Only a real change reaches the running tools: each one restarts to take it.
        let rate = tool_rate(limit, g.max_downloads);
        self.tool_rate.send_if_modified(|now| std::mem::replace(now, rate) != rate);
    }

    fn retry_policy(&self) -> RetryPolicy {
        let retries = self.settings.general.max_retries;
        match self.retry_base_ms {
            Some(ms) => RetryPolicy::with_base_ms(retries, ms),
            None => RetryPolicy::new(retries),
        }
    }

    /// Starts what the limits allow while running, then stops the run if nothing is left.
    pub(super) fn schedule(&mut self) {
        // Commands and reports call this as their last step. A package they completed
        // is announced before the idle check below can announce the whole run as done.
        self.judge_affected();
        self.pump_extractions();
        if matches!(self.run_state, RunState::Running | RunState::Paused) {
            let mut per_host: HashMap<String, usize> = HashMap::new();
            for r in self.running.values() {
                *per_host.entry(r.host.clone()).or_default() += 1;
            }
            let targets: HashSet<PathBuf> = self.running.values().map(|r| r.target.clone()).collect();
            let (running, holds) = (&self.running, &self.holds);
            let blocked = |id: LinkId| running.contains_key(&id) || holds.link_held(id);
            let busy = Busy {
                total: running.len(),
                per_host: &per_host,
                blocked: &blocked,
                targets: &targets,
            };
            let g = &self.settings.general;
            let registry = &self.registry;
            // A host's own limit, from the plugin for the link.
            let host_cap = |l: &LinkInfo| {
                let url = Url::parse(&l.url).ok()?;
                registry.find(&url)?.rules(&l.host).max_downloads.map(usize::from)
            };
            let limits = Limits::new(g.max_downloads, g.max_per_host);
            let picks = scheduler::pick(&self.model, busy, limits, &host_cap);
            for id in picks {
                self.start_transfer(id, false);
            }
        }
        self.check_idle();
    }

    fn check_idle(&mut self) {
        match self.run_state {
            RunState::StoppingAfterCurrent if self.running.is_empty() => {
                self.set_run_state(RunState::Stopped)
            }
            RunState::Running | RunState::Paused
                if self.running.is_empty() && !self.anything_pending() =>
            {
                if self.started_any {
                    self.emit(EngineEvent::Notice(Notice::AllFinished));
                }
                self.set_run_state(RunState::Stopped);
            }
            _ => {}
        }
    }

    /// Whether a link in the Downloads list may still run in this session without the
    /// user doing anything but answering a question.
    fn anything_pending(&self) -> bool {
        self.model.links_in(ListKind::Downloads).any(|l| {
            l.enabled
                && matches!(
                    l.state,
                    LinkState::Queued
                        | LinkState::Checking
                        | LinkState::Downloading
                        | LinkState::Waiting { .. }
                        | LinkState::NeedsInput { .. }
                )
        })
    }

    // ------------------------------------------------------------ transfer lifecycle

    /// Starts one run of `id` now. `forced` runs ignore the limits (the caller decides).
    pub(super) fn start_transfer(&mut self, id: LinkId, forced: bool) {
        // Commands run during the shutdown drain finish their file work; none starts a
        // download.
        if self.shutting_down {
            return;
        }
        let Some(target) = self.model.target_of(id) else { return };
        let Some(link) = self.model.link(id) else { return };
        let (url, host, expected) = (link.url.clone(), link.host.clone(), link.checksum.clone());
        let exists = self.exists_choice(id);
        let attempt = self.retry_attempt.remove(&id).unwrap_or(0);
        // Kept, not taken: every resolve of the link gets it (see `host_answer`).
        let answer = self.host_answer.get(&id).cloned();
        self.waiting.remove(&id);
        self.next_run += 1;
        let run = self.next_run;
        let cancel = CancellationToken::new();
        let live = Arc::new(LinkProgress::new());
        let (ended_tx, ended_rx) = watch::channel(());
        let job = Job {
            link: id,
            run,
            url,
            target: target.clone(),
            expected: expected.clone(),
            exists,
            attempt,
            policy: self.retry_policy(),
            settings: self.settings.clone(),
            secrets: self.secrets.clone(),
            clients: self.clients.clone(),
            registry: self.registry.clone(),
            answer,
            limiter: self.limiter.clone(),
            tool_rate: self.tool_rate.subscribe(),
            cancel: cancel.clone(),
            progress: live.clone(),
            report: self.me.clone(),
        };
        self.spawn(transfer::run(job, ended_tx));
        self.running.insert(
            id,
            Running {
                run,
                host,
                target,
                cancel,
                progress: live,
                meter: SpeedMeter::new(),
                intent: None,
                expected,
                ended: ended_rx,
            },
        );
        if let Some(link) = self.model.link_mut(id) {
            link.state = LinkState::Downloading;
            link.speed_bps = 0;
            link.eta_secs = None;
        }
        self.touch_link(id);
        if !forced || self.run_state != RunState::Stopped {
            self.started_any = true;
        }
    }

    /// What a run of `id` does when its file is already there. A file that is the
    /// link's own (it finished, then failed its checksum) is replaced without a
    /// question; otherwise the user's answer for this link, or the policy. The answer is
    /// kept, not taken: a retry wait or a global stop must not make the user answer
    /// twice now that the old file stays in place until the new one is complete.
    fn exists_choice(&self, id: LinkId) -> ExistsChoice {
        if self.model.owns_finished_file(id) {
            return ExistsChoice::Overwrite;
        }
        self.exists_answer
            .get(&id)
            .copied()
            .unwrap_or_else(|| ExistsChoice::from_policy(self.settings.general.file_exists))
    }

    /// Whether a running transfer writes to the file `id` would write to.
    pub(super) fn target_in_use(&self, id: LinkId) -> bool {
        self.model.target_of(id).is_some_and(|t| self.running.values().any(|r| r.target == t))
    }

    /// Cancels the run of `id`, if there is one; `intent` decides what its report may do.
    pub(super) fn cancel_run(&mut self, id: LinkId, intent: Intent) -> bool {
        match self.running.get_mut(&id) {
            Some(r) => {
                // A stronger reason wins: once discarded, a later stop must not revive
                // it, and a hand stop is not turned into a requeue by what comes after.
                let keeps = match r.intent {
                    Some(Intent::Discard) => true,
                    Some(Intent::Stop) => intent == Intent::Requeue,
                    Some(Intent::Requeue) | None => false,
                };
                if !keeps {
                    r.intent = Some(intent);
                }
                r.cancel.cancel();
                true
            }
            None => false,
        }
    }

    fn on_renamed(&mut self, id: LinkId, run: u64, name: String) {
        if self.running.get(&id).is_some_and(|r| r.run == run && r.intent.is_none()) {
            if let Some(link) = self.model.link_mut(id) {
                link.name = name;
                self.touch_link(id);
            }
        }
    }

    fn on_ended(&mut self, id: LinkId, run: u64, outcome: Outcome) {
        if self.running.get(&id).is_none_or(|r| r.run != run) {
            return;
        }
        let Some(r) = self.running.remove(&id) else { return };
        if let Some(link) = self.model.link_mut(id) {
            // A reset already set the count to zero; its old transfer must not undo that.
            if let (Some(bytes), false) = (r.progress.bytes(), r.intent == Some(Intent::Discard)) {
                link.bytes_loaded = bytes;
            }
            link.speed_bps = 0;
            link.eta_secs = None;
            link.connections = 0;
            // Whatever the intent: the file is there under that name, and the link must
            // name it, or it would be finished under a name no file has (a stop) or leave
            // a file nothing knows of (a reset, which then finds it like any file there).
            take_produced_name(&mut link.name, &outcome);
            self.touch_link(id);
            match (r.intent, outcome) {
                (Some(Intent::Discard), _) => {}
                (_, Outcome::Finished { .. }) => self.run_finished(id, r.expected.clone()),
                // The cancel already set the state; a failure while stopping changes nothing.
                (Some(_), _) => {}
                (None, Outcome::Failed(e)) => self.settle(id, LinkState::Failed { reason: e.to_string() }),
                (None, Outcome::Skipped(reason)) => self.settle(id, LinkState::Skipped { reason }),
                (None, Outcome::Cancelled) => self.set_state(id, LinkState::Queued),
                (None, Outcome::AskExists(path)) => self.ask_exists(id, path),
                (None, Outcome::AskHost(text)) => self.ask_host(id, text),
                (None, Outcome::RetryAfter { wait, attempt }) => self.start_wait(id, run, wait, attempt),
            }
        }
        self.schedule();
    }

    pub(super) fn set_state(&mut self, id: LinkId, state: LinkState) {
        // A reason is shown in the list and in notifications: like every text that
        // leaves the engine it carries no login from a link (see `without_logins`).
        let state = match state {
            LinkState::Failed { reason } => LinkState::Failed { reason: strip_url_credentials(&reason) },
            LinkState::Skipped { reason } => LinkState::Skipped { reason: strip_url_credentials(&reason) },
            other => other,
        };
        if let Some(link) = self.model.link_mut(id) {
            link.state = state;
            self.touch_link(id);
        }
    }

    pub(super) fn link_finished(&mut self, id: LinkId) {
        if let Some(link) = self.model.link_mut(id) {
            if link.size.is_none() {
                link.size = Some(link.bytes_loaded);
            }
            link.bytes_loaded = link.size.unwrap_or(link.bytes_loaded);
            link.finished_at = Some(unix_now());
        }
        self.settle(id, LinkState::Finished);
    }

    /// Puts the link into an end state, sends `PackageFailed` when that leaves nothing of
    /// the package to run and a link failed, and has the package judged for completeness
    /// (see `judge_affected`).
    pub(super) fn settle(&mut self, id: LinkId, state: LinkState) {
        let finished = state == LinkState::Finished;
        let done = finished || matches!(state, LinkState::Skipped { .. });
        // Every state that comes through here is an end state.
        self.host_answer.remove(&id);
        self.exists_answer.remove(&id);
        self.set_state(id, state);
        let Some((package, enabled)) = self.model.link(id).map(|l| (l.package_id, l.enabled)) else {
            return;
        };
        // A disabled link can still finish (forced, or disabled too late to stop it);
        // its file is not among the enabled ones, so it brings nothing new to announce.
        if finished && enabled {
            self.unannounce(package);
        }
        let mut failed = None;
        let mut pending = false;
        for l in self.model.links_of(package).filter(|l| l.enabled) {
            match &l.state {
                LinkState::Queued
                | LinkState::Checking
                | LinkState::Downloading
                | LinkState::Waiting { .. }
                | LinkState::NeedsInput { .. } => pending = true,
                LinkState::Failed { reason } if failed.is_none() => failed = Some(reason.clone()),
                _ => {}
            }
        }
        if let (false, Some(reason)) = (pending, failed) {
            if let Some(name) = self.model.package(package).map(|p| p.name.clone()) {
                self.emit(EngineEvent::Notice(Notice::PackageFailed { name, reason }));
            }
        }
        if done {
            self.affect(package);
        }
    }

    /// Names a package whose completeness the current command or report may have
    /// changed. Every path that can complete a package goes through here.
    pub(super) fn affect(&mut self, package: PackageId) {
        if !self.affected.contains(&package) {
            self.affected.push(package);
        }
    }

    /// Judges every package named by `affect` since the last call, once each. Called
    /// only where a command or report has made all its changes (`schedule`, `publish`),
    /// so a merge of several packages, or a removal of several links, is judged on its
    /// result and not on a state in between.
    fn judge_affected(&mut self) {
        for package in std::mem::take(&mut self.affected) {
            self.check_complete(package);
        }
    }

    /// An enabled link entered `Finished` in this package (it finished, arrived
    /// finished, or was enabled while finished): there is something new to announce.
    pub(super) fn unannounce(&mut self, package: PackageId) {
        if let Some(p) = self.model.package_mut(package) {
            if p.finish_announced {
                p.finish_announced = false;
                self.touch_package(package);
            }
        }
    }

    /// Announces the package if it is complete (in the Downloads list, every enabled
    /// link `Finished` or `Skipped`, at least one `Finished`) and this completion was not
    /// announced yet. The flag is saved with the package, so neither a restart nor a
    /// link skipped later announces the same files twice. Only `judge_affected` calls
    /// this; everything else names the package with `affect`.
    fn check_complete(&mut self, package: PackageId) {
        // A package merged away or emptied by the command is gone by now.
        let Some(p) = self.model.package(package) else { return };
        // Grabber packages are not downloads yet; confirming one has it judged.
        if p.list != ListKind::Downloads || p.finish_announced {
            return;
        }
        let mut any_finished = false;
        for l in self.model.links_of(package).filter(|l| l.enabled) {
            match l.state {
                LinkState::Finished => any_finished = true,
                LinkState::Skipped { .. } => {}
                _ => return,
            }
        }
        if !any_finished {
            return;
        }
        let name = p.name.clone();
        if let Some(p) = self.model.package_mut(package) {
            p.finish_announced = true;
        }
        self.touch_package(package);
        self.package_finished(package, name);
    }

    /// Every enabled link of the package is finished or skipped, at least one finished:
    /// announced, and its archives queued for unpacking (see `extraction.rs`).
    fn package_finished(&mut self, package: PackageId, name: String) {
        self.emit(EngineEvent::Notice(Notice::PackageFinished { name }));
        self.extract_finished(package);
    }

    fn start_wait(&mut self, id: LinkId, run: u64, wait: Duration, attempt: u32) {
        self.waiting.insert(id, Waiting { run, until: Instant::now() + wait });
        self.retry_attempt.insert(id, attempt);
        self.set_state(id, LinkState::Waiting { seconds_left: whole_seconds(wait) });
        let me = self.me.clone();
        self.spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(tx) = me.upgrade() {
                let _ = tx.send(Msg::Internal(Internal::WaitOver { link: id, run }));
            }
        });
    }

    fn on_wait_over(&mut self, id: LinkId, run: u64) {
        if self.waiting.get(&id).is_some_and(|w| w.run == run) {
            self.waiting.remove(&id);
            if matches!(self.model.link(id).map(|l| &l.state), Some(LinkState::Waiting { .. })) {
                self.set_state(id, LinkState::Queued);
            }
            self.schedule();
        }
    }

    /// Ends a retry countdown without running it (the link was stopped, reset, removed).
    pub(super) fn drop_wait(&mut self, id: LinkId) {
        self.waiting.remove(&id);
        self.retry_attempt.remove(&id);
    }

    /// Once the runs of `links` have ended, deletes `delete` (off the runtime), releases
    /// the holds on `release` (taken by the caller) and answers `reply`.
    pub(super) fn after_ended(
        &mut self,
        links: &[LinkId],
        delete: Vec<(LinkId, Doomed)>,
        release: Vec<LinkId>,
        reply: Option<Reply>,
    ) {
        let mut ends: Vec<watch::Receiver<()>> =
            links.iter().filter_map(|l| self.running.get(l)).map(|r| r.ended.clone()).collect();
        self.spawn_file_job(async move {
            for end in &mut ends {
                // Only ever errors, when the transfer task drops its sender.
                while end.changed().await.is_ok() {}
            }
            let failed = if delete.is_empty() {
                Vec::new()
            } else {
                tokio::task::spawn_blocking(move || delete_files(delete)).await.unwrap_or_default()
            };
            Internal::Cleaned { release, failed, reply }
        });
    }

    fn on_cleaned(&mut self, release: Vec<LinkId>, failed: Vec<(LinkId, String)>, reply: Option<Reply>) {
        for id in release {
            self.holds.release_link(id);
        }
        for (id, reason) in failed {
            // A removed link is gone from the list, so the warning is the only trace.
            self.emit(EngineEvent::Notice(Notice::Warning { text: reason.clone() }));
            if self.model.link(id).is_some() {
                self.settle(id, LinkState::Failed { reason });
            }
        }
        self.schedule();
        if let Some(reply) = reply {
            self.reply(reply);
        }
    }

    fn progress_tick(&mut self) {
        let now = Instant::now();
        let mut ticks = Vec::new();
        let mut sized = Vec::new();
        for (id, r) in self.running.iter_mut() {
            let Some(link) = self.model.link_mut(*id) else { continue };
            if link.state != LinkState::Downloading {
                continue;
            }
            let (tick, size_changed) = progress::update(link, &r.progress, &mut r.meter, now);
            ticks.push(tick);
            self.dirty.progress(*id);
            if size_changed {
                sized.push(*id);
            }
        }
        for id in sized {
            self.touch_link(id);
        }
        if !ticks.is_empty() {
            ticks.sort_by_key(|t| t.id);
            self.emit(EngineEvent::Progress(ticks));
        }
    }

    fn countdown(&mut self) {
        let now = Instant::now();
        let mut changed = Vec::new();
        for (id, w) in &self.waiting {
            let left = whole_seconds(w.until.saturating_duration_since(now));
            if let Some(link) = self.model.link_mut(*id) {
                if matches!(link.state, LinkState::Waiting { seconds_left } if seconds_left != left) {
                    link.state = LinkState::Waiting { seconds_left: left };
                    changed.push(*id);
                }
            }
        }
        for id in changed {
            self.touch_link(id);
        }
    }

    /// Stops every transfer (their links go back to `Queued`), lets every file job
    /// finish and settles what it reports (deletions, moves; a copy across volumes stops
    /// early and is undone), writes everything and closes the database.
    async fn shutdown(&mut self, rx: &mut UnboundedReceiver<Msg>) {
        self.shutting_down = true;
        self.file_cancel.store(true, Ordering::SeqCst);
        self.stop_extractions();
        let ids: Vec<LinkId> = self.running.keys().copied().collect();
        self.stop_runs(&ids, Intent::Requeue, LinkState::Queued);
        self.set_run_state(RunState::Stopped);
        let ends: Vec<watch::Receiver<()>> = self.running.values().map(|r| r.ended.clone()).collect();
        for mut end in ends {
            while end.changed().await.is_ok() {}
        }
        // A report can start another job (a move after its transfers ended), and a
        // released hold lets a waiting command run, which may start file work of its
        // own (a reset or removal asked for before the shutdown). Repeat until nothing
        // runs, nothing is left to read and nothing waits.
        loop {
            for mut job in std::mem::take(&mut self.file_jobs) {
                while job.changed().await.is_ok() {}
            }
            let mut read_any = false;
            while let Ok(msg) = rx.try_recv() {
                read_any = true;
                match msg {
                    Msg::Internal(internal) => self.internal(internal).await,
                    // Arrived after the shutdown: not run, the caller sees the engine closed.
                    Msg::Command(_) => {}
                }
            }
            let waiting = self.parked.len();
            self.unpark().await;
            let ran_any = self.parked.len() < waiting;
            if !read_any && !ran_any && self.file_jobs.is_empty() {
                break;
            }
        }
        // Every hold is released by its job's report, so nothing can still be waiting;
        // should anything be, its caller sees the engine closed.
        self.parked.clear();
        // Normally empty by now: every end report was read above.
        for (id, r) in std::mem::take(&mut self.running) {
            if r.intent == Some(Intent::Discard) {
                continue;
            }
            if let (Some(link), Some(bytes)) = (self.model.link_mut(id), r.progress.bytes()) {
                link.bytes_loaded = bytes;
                link.speed_bps = 0;
                link.connections = 0;
                self.touch_link(id);
            }
        }
        self.publish();
        // Retry timers and cleanup waiters have nothing left to report to.
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|p| p.into_inner()));
        tasks.shutdown().await;
        self.save_before_closing().await;
        self.persist.close().await;
    }
}

/// The last door for texts on their way out: a warning or a failure notice never
/// carries the user name or password of a URL (a link may be typed as
/// `https://user:password@host/file`, and it stays so only in the list). The places that
/// build such texts already leave logins out; this holds whatever a later one forgets.
fn without_logins(event: EngineEvent) -> EngineEvent {
    match event {
        EngineEvent::Notice(Notice::Warning { text }) => {
            EngineEvent::Notice(Notice::Warning { text: strip_url_credentials(&text) })
        }
        EngineEvent::Notice(Notice::PackageFailed { name, reason }) => {
            EngineEvent::Notice(Notice::PackageFailed { name, reason: strip_url_credentials(&reason) })
        }
        EngineEvent::Notice(Notice::ScanFinished { text, complete }) => {
            EngineEvent::Notice(Notice::ScanFinished { text: strip_url_credentials(&text), complete })
        }
        other => other,
    }
}

fn ticker(ms: u64) -> tokio::time::Interval {
    let mut t = interval(Duration::from_millis(ms));
    // After a busy stretch, carry on at the normal pace instead of firing a burst.
    t.set_missed_tick_behavior(MissedTickBehavior::Delay);
    t
}

/// A tool download's share of the speed limit: the limit split evenly over the download
/// slots (a tool cannot share one budget with the others, so each gets its part), never
/// below `TOOL_MIN_RATE_BPS`. `None` without a limit.
pub(super) fn tool_rate(limit_bps: Option<u64>, max_downloads: u32) -> Option<u64> {
    limit_bps.map(|limit| (limit / u64::from(max_downloads.max(1))).max(TOOL_MIN_RATE_BPS))
}

fn whole_seconds(d: Duration) -> u32 {
    u32::try_from(d.as_millis().div_ceil(1000)).unwrap_or(u32::MAX)
}

pub(super) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Something of a link's to delete, said by whoever knows what it is: the name alone
/// never decides, so a file the user named like a work folder is deleted as a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Doomed {
    File(PathBuf),
    /// A tool work folder, removed with everything in it.
    ToolWork(PathBuf),
}

/// The link takes the name the finished file got, if the outcome carries one.
fn take_produced_name(name: &mut String, outcome: &Outcome) {
    if let Outcome::Finished { name: Some(produced) } = outcome {
        name.clone_from(produced);
    }
}

/// Deletes each file or work folder; one that is not there is fine. Returns the failures.
fn delete_files(files: Vec<(LinkId, Doomed)>) -> Vec<(LinkId, String)> {
    files
        .into_iter()
        .filter_map(|(id, doomed)| {
            let (removed, path) = match &doomed {
                Doomed::File(path) => (std::fs::remove_file(path), path),
                Doomed::ToolWork(path) => (std::fs::remove_dir_all(path), path),
            };
            match removed {
                Ok(()) => None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => Some((id, format!("Could not delete {}: {e}", path.display()))),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::TOOL_WORK_PREFIX;

    #[test]
    fn tool_rate_is_an_equal_share() {
        assert_eq!(tool_rate(None, 3), None);
        assert_eq!(tool_rate(Some(300_000), 3), Some(100_000));
        assert_eq!(tool_rate(Some(2000), 20), Some(TOOL_MIN_RATE_BPS));
        assert_eq!(tool_rate(Some(5000), 0), Some(5000));
    }

    #[test]
    fn work_folders_are_removed_whole_and_missing_ones_are_fine() {
        let dir = tempfile::TempDir::new().unwrap();
        let work = dir.path().join(format!("{TOOL_WORK_PREFIX}7"));
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("media.mp4.part"), b"x").unwrap();
        let file = dir.path().join("a.bin.part");
        std::fs::write(&file, b"x").unwrap();
        // A finished file the user named like a work folder is deleted as the file it is.
        let look_alike = dir.path().join(format!("{TOOL_WORK_PREFIX}9"));
        std::fs::write(&look_alike, b"x").unwrap();
        let gone = dir.path().join(format!("{TOOL_WORK_PREFIX}8"));
        let failed = delete_files(vec![
            (LinkId(7), Doomed::ToolWork(work.clone())),
            (LinkId(7), Doomed::File(file.clone())),
            (LinkId(9), Doomed::File(look_alike.clone())),
            (LinkId(8), Doomed::ToolWork(gone)),
        ]);
        assert!(failed.is_empty(), "{failed:?}");
        assert!(!work.exists() && !file.exists() && !look_alike.exists());
        // A folder is never taken for a file: deleting one as a file fails and says so.
        std::fs::create_dir_all(&work).unwrap();
        assert_eq!(delete_files(vec![(LinkId(7), Doomed::File(work.clone()))]).len(), 1);
        assert!(work.exists());
    }

    #[test]
    fn a_finish_with_a_produced_name_renames_the_link_whatever_else_happened() {
        let mut name = "Clip.mp4".to_string();
        take_produced_name(&mut name, &Outcome::Finished { name: None });
        assert_eq!(name, "Clip.mp4");
        take_produced_name(&mut name, &Outcome::Cancelled);
        assert_eq!(name, "Clip.mp4");
        take_produced_name(&mut name, &Outcome::Finished { name: Some("Clip.m4a".into()) });
        assert_eq!(name, "Clip.m4a");
    }
}
