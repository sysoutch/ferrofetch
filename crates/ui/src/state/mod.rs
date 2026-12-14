//! Everything the UI knows, as signals: the lists, the run state, the settings, the
//! window's own preferences, open prompts, notices and the status-bar totals.

pub mod appearance;
mod apply;
pub mod lists;
pub mod notices;
pub mod prefs;
pub mod prompts;
pub mod run;
pub mod settings;
pub mod totals;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ferrofetch_shared::EngineEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;

pub use lists::Lists;
pub use notices::{perform, NoticeStore};
pub use prefs::{Prefs, Tab};
pub use prompts::PromptStore;
pub use run::RunStore;
pub use settings::SettingsStore;
pub use totals::TotalsStore;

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
    /// False until the first snapshot has arrived.
    pub loaded: RwSignal<bool>,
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
        loaded: RwSignal::new(false),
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

/// Events that arrive while a snapshot loads. They are applied after it, so nothing
/// that happened between the snapshot being taken and arriving is lost; applying an
/// event the snapshot already contains is harmless (upserts and removals repeat
/// cleanly, prompts are not added twice).
type Pending = Rc<RefCell<Option<Vec<EngineEvent>>>>;

/// Subscribes to the engine first, then loads the snapshot; reloads it on resync.
pub fn connect() {
    let backend = backend::backend();
    let pending: Pending = Rc::new(RefCell::new(Some(Vec::new())));

    let buffer = Rc::clone(&pending);
    backend.on_event(Box::new(move |event| {
        let held = match buffer.borrow_mut().as_mut() {
            Some(waiting) => {
                waiting.push(event);
                None
            }
            None => Some(event),
        };
        if let Some(event) = held {
            apply::apply(event);
        }
    }));

    let for_resync = Rc::clone(&pending);
    backend.on_resync(Box::new(move || load_snapshot(Rc::clone(&for_resync))));

    load_snapshot(pending);
}

fn load_snapshot(pending: Pending) {
    pending.borrow_mut().get_or_insert_with(Vec::new);
    spawn_local(async move {
        match backend::snapshot().await {
            Ok(snapshot) => {
                apply::snapshot(snapshot);
                stores().loaded.set(true);
            }
            Err(error) => notices::action_failed(error),
        }
        // Applied outside the borrow: applying never touches the buffer, but a handler
        // must not find it borrowed either.
        let held = pending.borrow_mut().take().unwrap_or_default();
        for event in held {
            apply::apply(event);
        }
    });
}
