//! Everything the UI knows, as signals: the lists, the run state, the settings, the
//! window's own preferences, open prompts, notices and the status-bar totals.

pub mod appearance;
mod apply;
pub mod debug_counters;
pub mod lists;
pub mod notices;
pub mod prefs;
pub mod prompts;
mod proxy_ids;
pub mod recent_folders;
pub mod run;
pub mod settings;
pub mod totals;
pub mod ui_prefs;

use ferrofetch_shared::view::snapshot_loads::SnapshotLoads;
use ferrofetch_shared::{set_page_path_style, AppInfo, Countdown, EngineEvent};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::cell::{Cell, RefCell};

use crate::backend;

pub use lists::Lists;
pub use notices::{perform, NoticeStore};
pub use prefs::{Prefs, SettingsPage, Tab};
pub use prompts::PromptStore;
pub use recent_folders::RecentFolders;
pub use run::RunStore;
pub use settings::SettingsStore;
pub use totals::TotalsStore;
pub use ui_prefs::UiPrefs;

/// All stores. Every field is a handle to signals, so this is `Copy`.
#[derive(Clone, Copy)]
pub struct Stores {
    pub lists: Lists,
    pub run: RunStore,
    pub settings: SettingsStore,
    pub prefs: Prefs,
    pub prompts: PromptStore,
    pub notices: NoticeStore,
    pub totals: TotalsStore,
    /// The list views' column layout, sort and open packages.
    pub ui: UiPrefs,
    /// The add-links dialog's recently used folders.
    pub recent_folders: RecentFolders,
    /// Whether the first snapshot has arrived, or failed.
    pub load: RwSignal<LoadState>,
    /// The when-finished countdown the shell is running, if any.
    pub countdown: RwSignal<Option<Countdown>>,
    /// What the shell says about itself (version, data folder, path style); `None`
    /// until it has answered.
    pub app_info: RwSignal<Option<AppInfo>>,
    /// Whether the system's password store answers (`Snapshot::secret_store_available`);
    /// the pages that save passwords say so when it does not.
    pub secret_store_available: RwSignal<bool>,
}

thread_local! {
    /// Set once by `init`. Global rather than context because event handlers and
    /// backend callbacks run outside any reactive owner.
    static STORES: Cell<Option<Stores>> = const { Cell::new(None) };
}

/// Creates the stores under the current (root) owner.
pub fn init() -> Stores {
    let totals = TotalsStore::new();
    let stores = Stores {
        lists: Lists::new(),
        run: RunStore::new(totals.totals),
        settings: SettingsStore::new(),
        prefs: Prefs::new(),
        prompts: PromptStore::new(),
        notices: NoticeStore::new(),
        totals,
        ui: UiPrefs::new(),
        recent_folders: RecentFolders::new(),
        load: RwSignal::new(LoadState::Loading),
        countdown: RwSignal::new(None),
        app_info: RwSignal::new(None),
        secret_store_available: RwSignal::new(true),
    };
    STORES.with(|cell| cell.set(Some(stores)));
    stores.totals.start_idle_sampler();
    stores
}

pub fn stores() -> Stores {
    STORES
        .with(Cell::get)
        .expect("state::init runs before anything reads the stores")
}

thread_local! {
    /// One snapshot load at a time, and the events held while it runs
    /// (`ferrofetch_shared::view::snapshot_loads`, tested there).
    static LOADS: RefCell<SnapshotLoads<EngineEvent>> = RefCell::new(SnapshotLoads::new());
}

fn with_loads<T>(f: impl FnOnce(&mut SnapshotLoads<EngineEvent>) -> T) -> T {
    LOADS.with(|loads| f(&mut loads.borrow_mut()))
}

/// Whether the lists are there yet.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadState {
    /// The first snapshot is on its way.
    Loading,
    Ready,
    /// The first snapshot could not be loaded; the reason, as the shell gave it.
    Failed(String),
}

/// Subscribes to the engine first, then loads the snapshot; loads it again on resync.
pub fn connect() {
    let backend = backend::backend();
    backend.on_event(Box::new(|event| {
        if let Some(event) = with_loads(|loads| loads.event(event)) {
            apply::apply(event);
        }
    }));
    backend.on_resync(Box::new(request_load));
    backend.on_countdown(Box::new(|countdown| {
        stores()
            .countdown
            .set(countdown.is_running().then_some(countdown));
    }));
    request_load();
    load_app_info();
}

/// Asks the shell once what it is. Until it answers, a typed folder passes in either
/// path style and the engine has the last word; an answer that never comes only means
/// that stays so.
fn load_app_info() {
    spawn_local(async move {
        if let Ok(info) = backend::app_info().await {
            set_page_path_style(info.path_style);
            stores().app_info.set(Some(info));
        }
    });
}

/// The Retry button of the failed-start screen.
pub fn retry_load() {
    stores().load.set(LoadState::Loading);
    request_load();
}

fn request_load() {
    if with_loads(|loads| loads.request()) {
        run_load();
    }
}

fn run_load() {
    spawn_local(async move {
        let load = stores().load;
        let loaded = match backend::snapshot().await {
            Ok(snapshot) => {
                apply::snapshot(snapshot);
                if load.get_untracked() != LoadState::Ready {
                    load.set(LoadState::Ready);
                }
                true
            }
            // Before the first snapshot there is nothing to show: say so in its place.
            // Later the old lists stay and the failure is a notice.
            Err(error) if load.get_untracked() != LoadState::Ready => {
                load.set(LoadState::Failed(error));
                false
            }
            Err(error) => {
                notices::action_failed(error);
                false
            }
        };
        // Applied outside the borrow; applying never touches the load bookkeeping.
        let after = with_loads(|loads| loads.ended(loaded));
        for event in after.events {
            apply::apply(event);
        }
        if after.load_again {
            run_load();
        }
    });
}
