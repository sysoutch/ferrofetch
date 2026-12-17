//! The public handle everything goes through. Cheap to clone; every method sends one
//! message to the engine task and waits until it is done, so a call returns with its
//! change applied and its events sent.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ferrofetch_shared::{
    next_revision, normalize_settings, AddLinksRequest, EngineEvent, LinkId, LinkPatch, ListKind, MoveTarget, PackagePatch,
    Priority, PromptAnswer, RemoveMode, RunState, Selection, Settings, Snapshot,
};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};

use crate::constants::SKIPPED_IDS_SHOWN;
use crate::error::EngineError;
use crate::events::EventBus;
use crate::plugins::Registry;
use crate::queue::{Actor, ActorParts, Clients, Command, Model, Msg, Persist, Reply, WatchedSecrets};
use crate::storage::{load_settings, save_settings, RowKind, SecretStore, SkippedRow, Store};
use crate::throttle::Limiter;

pub type Result<T> = std::result::Result<T, EngineError>;

pub struct EngineConfig {
    /// Where the list database and the settings file live.
    pub data_dir: PathBuf,
    /// Used when the settings name no download folder yet; the shell knows the user's.
    pub default_download_dir: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    /// `Some(ms)`: the first retry wait is `ms` milliseconds instead of the real
    /// seconds (later waits double as usual), so tests finish quickly.
    pub retry_scale_ms: Option<u64>,
    /// The host plugins links are resolved with; `Registry::with_builtin()` normally.
    pub registry: Arc<Registry>,
}

#[derive(Clone)]
pub struct Engine {
    tx: mpsc::UnboundedSender<Msg>,
    bus: EventBus,
    shared: Arc<Shared>,
}

struct Shared {
    actor: Mutex<Option<JoinHandle<()>>>,
    // Reached directly only by the simulated kill; the engine task owns them otherwise.
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    tasks: Arc<Mutex<JoinSet<()>>>,
    #[cfg_attr(not(feature = "test-util"), allow(dead_code))]
    persist: Arc<Persist>,
    /// The same clients the engine task uses; rebuilt in place when the connection
    /// settings change, so requests made outside the engine follow them too.
    clients: Arc<Clients>,
}

impl Engine {
    /// Loads settings and lists from `cfg.data_dir` and starts the engine task. Fails
    /// when either cannot be read at all; smaller problems end up in `Snapshot.warnings`.
    pub async fn open(cfg: EngineConfig) -> Result<Engine> {
        let dir = cfg.data_dir.clone();
        let loaded_settings = blocking(move || load_settings(&dir)).await?.map_err(storage)?;
        let mut settings = loaded_settings.settings;
        // A hand-edited file may hold a zero or an absurd number; the engine runs on values
        // in range (and so does every update, see `update_settings`).
        normalize_settings(&mut settings);
        let mut warnings: Vec<String> = loaded_settings.warning.into_iter().collect();

        let dir = cfg.data_dir.clone();
        let (store, lists, next_ids) = blocking(move || {
            let store = Store::open(&dir)?;
            let lists = store.load()?;
            let next_ids = store.next_ids()?;
            Ok::<_, crate::storage::StorageError>((store, lists, next_ids))
        })
        .await?
        .map_err(storage)?;
        if !lists.skipped.is_empty() {
            warnings.push(describe_skipped(&lists.skipped));
        }

        if settings.general.download_dir.trim().is_empty() {
            settings.general.download_dir = cfg.default_download_dir.display().to_string();
            // A change like any other: a save built on the settings before it is refused.
            settings.revision = next_revision(settings.revision);
            let (dir, s) = (cfg.data_dir.clone(), settings.clone());
            if let Err(e) = blocking(move || save_settings(&dir, &s)).await? {
                warnings.push(e.to_string());
            }
        }

        // Created first: the watched password store reports to the engine task.
        let (tx, rx) = mpsc::unbounded_channel();
        let secrets: Arc<dyn SecretStore> = Arc::new(WatchedSecrets::new(cfg.secrets, tx.downgrade()));

        let (connection, for_clients) = (settings.connection.clone(), secrets.clone());
        let clients = blocking(move || Clients::build(&connection, for_clients.as_ref()))
            .await?
            .map_err(|e| EngineError(format!("The connection settings cannot be used: {e}")))?;

        let autostart = settings.general.autostart_on_launch;
        let clients = Arc::new(clients);
        let persist = Arc::new(Persist::start(store));
        let tasks = Arc::new(Mutex::new(JoinSet::new()));
        let bus = EventBus::new();
        let actor = Actor::new(ActorParts {
            model: Model::new(lists.packages, lists.links, next_ids),
            settings,
            data_dir: cfg.data_dir,
            secrets,
            retry_base_ms: cfg.retry_scale_ms,
            registry: cfg.registry,
            limiter: Limiter::unlimited(),
            clients: clients.clone(),
            bus: bus.clone(),
            persist: persist.clone(),
            tasks: tasks.clone(),
            me: tx.downgrade(),
            warnings,
        });
        let handle = tokio::spawn(actor.run(rx));
        let engine = Engine {
            tx,
            bus,
            shared: Arc::new(Shared { actor: Mutex::new(Some(handle)), tasks, persist, clients }),
        };
        if autostart {
            engine.start().await;
        }
        Ok(engine)
    }

    /// Every change from now on. Take the snapshot after subscribing so nothing is missed.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.bus.subscribe()
    }

    pub async fn snapshot(&self) -> Snapshot {
        self.ask(Command::Snapshot).await.unwrap_or_else(|| Snapshot {
            packages: Vec::new(),
            links: Vec::new(),
            run_state: RunState::Stopped,
            settings: Settings::default(),
            warnings: vec!["The engine has shut down.".into()],
            prompts: Vec::new(),
            secret_store_available: true,
        })
    }

    /// Every link in `req.text` that is in neither list yet goes into the Grabber at
    /// once, checking (or unsupported, never checked); returns then. Checks run in the
    /// background; afterwards the links are filtered, packaged and wait to be confirmed
    /// (or move on by themselves with auto add, or auto start). Fails only when the text
    /// holds no link at all.
    pub async fn add_links(&self, req: AddLinksRequest) -> Result<()> {
        self.ask(|r| Command::AddLinks(req, r))
            .await
            .unwrap_or_else(|| Err(EngineError("The engine has shut down.".into())))
    }

    /// Selected Grabber links (a package: all its links; an empty selection: the whole
    /// Grabber) that can be downloaded go to Downloads, joining the package of the same
    /// name and folder there. Offline, web page, unsupported and still checking links stay.
    pub async fn confirm(&self, sel: Selection) -> Result<()> {
        self.call(|r| Command::Confirm(sel, r)).await;
        Ok(())
    }

    /// For a Grabber link that is a web page: the file links on the page replace it in
    /// its package (checked like pasted links). Returns at once; with none found it stays
    /// and a warning says so.
    pub async fn scan_page(&self, link: LinkId) {
        self.call(|r| Command::ScanPage(link, r)).await
    }

    /// For a Grabber link that is a web page: the page and the pages it links to are
    /// read, `depth` levels below it (1 to 3), on its own host only unless
    /// `other_sites`, at most 200 pages and within the checks' limits; only links in the
    /// pages' HTML are followed. The file links found join its package as a page scan's
    /// do, each with the page it was found on as its source. Returns at once; the link
    /// shows the progress, and one notice tells how the scan went.
    pub async fn scan_deeper(&self, link: LinkId, depth: u8, other_sites: bool) {
        self.call(|r| Command::ScanDeeper(link, depth, other_sites, r)).await
    }

    /// Stops a deep scan of `link`; the files it found so far stay.
    pub async fn cancel_scan(&self, link: LinkId) {
        self.call(|r| Command::CancelScan(link, r)).await
    }

    /// For a Grabber link that is a web page: the page itself is the download.
    pub async fn download_anyway(&self, link: LinkId) {
        self.call(|r| Command::DownloadAnyway(link, r)).await
    }

    /// The selected Grabber links are checked again.
    pub async fn recheck(&self, sel: Selection) {
        self.call(|r| Command::Recheck(sel, r)).await
    }

    pub async fn start(&self) {
        self.call(Command::Start).await
    }

    /// Returns once the stopped transfers have ended.
    pub async fn stop(&self) {
        self.call(Command::Stop).await
    }

    pub async fn set_paused(&self, paused: bool) {
        self.call(|r| Command::SetPaused(paused, r)).await
    }

    pub async fn stop_after_current(&self, on: bool) {
        self.call(|r| Command::StopAfterCurrent(on, r)).await
    }

    pub async fn force_start(&self, sel: Selection) {
        self.call(|r| Command::ForceStart(sel, r)).await
    }

    pub async fn stop_items(&self, sel: Selection) {
        self.call(|r| Command::StopItems(sel, r)).await
    }

    /// Returns once `.part`, its state and finished files are deleted.
    pub async fn reset(&self, sel: Selection) {
        self.call(|r| Command::Reset(sel, r)).await
    }

    pub async fn retry(&self, sel: Selection) {
        self.call(|r| Command::Retry(sel, r)).await
    }

    /// Returns once the removed transfers have ended (and, with files, those are deleted).
    pub async fn remove(&self, sel: Selection, mode: RemoveMode) {
        self.call(|r| Command::Remove(sel, mode, r)).await
    }

    pub async fn set_enabled(&self, sel: Selection, enabled: bool) {
        self.call(|r| Command::SetEnabled(sel, enabled, r)).await
    }

    pub async fn set_priority(&self, sel: Selection, p: Priority) {
        self.call(|r| Command::SetPriority(sel, p, r)).await
    }

    pub async fn move_items(&self, sel: Selection, to: MoveTarget) {
        self.call(|r| Command::Move(sel, to, r)).await
    }

    /// Makes a column sort the real order of `list`, packages and the links inside them.
    pub async fn sort_list(&self, list: ListKind, column: String, ascending: bool) {
        self.call(|r| Command::Sort(list, column, ascending, r)).await
    }

    pub async fn update_package(&self, p: PackagePatch) {
        self.call(|r| Command::UpdatePackage(p, r)).await
    }

    pub async fn update_link(&self, p: LinkPatch) {
        self.call(|r| Command::UpdateLink(p, r)).await
    }

    pub async fn merge_packages(&self, sel: Selection, name: String) {
        self.call(|r| Command::Merge(sel, name, r)).await
    }

    pub async fn split_to_new_package(&self, links: Vec<LinkId>, name: String) {
        self.call(|r| Command::Split(links, name, r)).await
    }

    /// Saves `s` when it is based on the engine's current `Settings::revision`; then the
    /// revision goes up by one. Otherwise nothing changes and the answer is the error
    /// `SETTINGS_CHANGED_MEANWHILE`. `login_hosts` is never taken from `s`: only
    /// `set_login` and `remove_login` change that list.
    pub async fn update_settings(&self, s: Settings) -> Result<()> {
        self.ask(|r| Command::UpdateSettings(Box::new(s), r))
            .await
            .unwrap_or_else(|| Err(EngineError("The engine has shut down.".into())))
    }

    /// Stores the login for `host`; a credential store that refuses the password is an
    /// error (naming the entry, never the password) and nothing changes.
    pub async fn set_login(&self, host: String, user: String, password: String) -> Result<()> {
        self.ask(|reply| Command::SetLogin { host, user, password, reply }).await.unwrap_or_else(shut_down)
    }

    /// Removes the login for `host` and its stored password; an error when the credential
    /// store refuses the delete, and then nothing changes.
    pub async fn remove_login(&self, host: String) -> Result<()> {
        self.ask(|r| Command::RemoveLogin(host, r)).await.unwrap_or_else(shut_down)
    }

    /// Keeps the password of the proxy at `host:port` in the credential store (`None`
    /// deletes it); the proxies are set up again, so transfers started from now on use
    /// it. The settings do not change: a password is never part of them.
    /// An error when the credential store refuses the write or the delete.
    pub async fn set_proxy_password(&self, host: String, port: u16, password: Option<String>) -> Result<()> {
        self.ask(|reply| Command::SetProxyPassword { host, port, password, reply }).await.unwrap_or_else(shut_down)
    }

    /// Unpacks the archives of the selected packages (and of the packages of selected
    /// links) now, whether or not auto-extract is on and whether or not they were
    /// unpacked before. A package with no complete archive among its finished files is
    /// left alone.
    pub async fn extract_now(&self, sel: Selection) {
        self.call(|r| Command::ExtractNow(sel, r)).await
    }

    pub async fn answer_prompt(&self, id: u64, answer: PromptAnswer) {
        self.call(|r| Command::AnswerPrompt(id, answer, r)).await
    }

    /// An HTTP client for a request made on the engine's behalf outside a transfer (the
    /// video tool's download): the user's proxy, timeouts and user agent, chosen exactly
    /// as for a transfer. With a proxy switched on and none usable this fails; it never
    /// hands out a client that would go out directly instead.
    pub async fn http_client(&self) -> Result<reqwest::Client> {
        self.shared.clients.pick().await.map_err(|reason| EngineError(reason.into()))
    }

    /// Stops transfers, waits for them, writes everything and closes the database; the
    /// data folder can be opened again afterwards.
    ///
    /// File work already asked for is completed first: deletions of `reset` and
    /// `remove`, and commands issued before this call that were waiting for a file move
    /// run once it ends (a copy across volumes is stopped early and undone, so the move
    /// itself is not made). Commands issued after this call are not run; they return
    /// without effect, as do all later calls.
    pub async fn shutdown(&self) {
        self.call(Command::Shutdown).await;
        let handle = lock(&self.shared.actor).take();
        if let Some(handle) = handle {
            let _ = handle.await;
        }
    }

    /// Simulates the process being killed: the engine's tasks stop where they are, with
    /// nothing flushed, and the database is released so the folder can be opened again.
    #[cfg(feature = "test-util")]
    #[doc(hidden)]
    pub async fn abort_for_tests(&self) {
        let handle = lock(&self.shared.actor).take();
        if let Some(handle) = handle {
            handle.abort();
            let _ = handle.await;
        }
        let mut tasks = std::mem::take(&mut *lock(&self.shared.tasks));
        tasks.shutdown().await;
        self.shared.persist.abort().await;
    }

    /// Makes the next `count` saves of the list database fail (`u32::MAX`: all of them
    /// until called with 0), as a full disk or a file locked by another program would.
    #[cfg(feature = "test-util")]
    #[doc(hidden)]
    pub fn fail_list_saves_for_tests(&self, count: u32) {
        self.shared.persist.fail_next_saves(count);
    }

    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Option<T> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(Msg::Command(make(reply))).ok()?;
        answer.await.ok()
    }

    /// After shutdown there is nothing left to do, so a call simply returns.
    async fn call(&self, make: impl FnOnce(Reply) -> Command) {
        let _ = self.ask(make).await;
    }
}

/// The answer of a call made after the engine has shut down.
fn shut_down() -> Result<()> {
    Err(EngineError("The engine has shut down.".into()))
}

fn storage(e: crate::storage::StorageError) -> EngineError {
    EngineError(e.to_string())
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| EngineError(e.to_string()))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// One line for all unreadable rows: how many, the first few, and the first reason.
fn describe_skipped(rows: &[SkippedRow]) -> String {
    let shown: Vec<String> = rows
        .iter()
        .take(SKIPPED_IDS_SHOWN)
        .map(|r| match r.kind {
            RowKind::Package => format!("package {}", r.id),
            RowKind::Link => format!("link {}", r.id),
        })
        .collect();
    let more = if rows.len() > SKIPPED_IDS_SHOWN { ", …" } else { "" };
    format!(
        "{} saved list entries could not be read and are not shown ({}{more}). First problem: {}",
        rows.len(),
        shown.join(", "),
        rows[0].reason
    )
}
