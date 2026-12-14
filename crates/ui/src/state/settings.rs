//! The engine's settings as the UI shows them, and the one way to change them. The
//! sequencing (one send at a time, echoes that do not revert newer edits, a failure
//! that undoes only its own edits) is `ferrofetch_shared::view::settings_sync`, tested
//! there; this file connects it to the backend and to a signal.

use std::cell::RefCell;
use std::rc::Rc;

use ferrofetch_shared::view::settings_sync::SettingsSync;
use ferrofetch_shared::Settings;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;

use super::notices;

thread_local! {
    /// The bookkeeping holds closures (`Rc`), so it lives beside the signal, not in it.
    static SYNC: RefCell<SettingsSync<Settings>> = RefCell::new(SettingsSync::new(Settings::default()));
}

fn with_sync<T>(f: impl FnOnce(&mut SettingsSync<Settings>) -> T) -> T {
    SYNC.with(|sync| f(&mut sync.borrow_mut()))
}

#[derive(Clone, Copy)]
pub struct SettingsStore {
    /// What the UI shows: the engine's settings with the user's unconfirmed edits.
    pub current: RwSignal<Settings>,
}

impl SettingsStore {
    pub fn new() -> Self {
        Self {
            current: RwSignal::new(with_sync(|sync| sync.local().clone())),
        }
    }

    /// Applies `edit` at once (theme, language and density switch without waiting) and
    /// sends the result through `update_settings` when no other send is under way.
    /// `edit` must set values decided by the caller, not flip them: it may be applied
    /// again on a newer base from the engine.
    pub fn change(&self, edit: impl Fn(&mut Settings) + 'static) {
        let send = with_sync(|sync| sync.edit(Rc::new(edit)));
        self.publish();
        if let Some(value) = send {
            self.send(value);
        }
    }

    /// The engine's settings arrived (`SettingsChanged` or a snapshot).
    pub fn engine_reported(&self, settings: Settings) {
        with_sync(|sync| sync.engine_reported(settings));
        self.publish();
    }

    /// Sends `first`, then whatever the bookkeeping asks for next, one at a time.
    fn send(&self, first: Settings) {
        let store = *self;
        spawn_local(async move {
            let mut next = Some(first);
            while let Some(value) = next.take() {
                next = match backend::update_settings(value).await {
                    Ok(()) => with_sync(|sync| sync.send_succeeded()),
                    Err(error) => {
                        notices::action_failed(error);
                        with_sync(|sync| sync.send_failed())
                    }
                };
                store.publish();
            }
        });
    }

    fn publish(&self) {
        let local = with_sync(|sync| sync.local().clone());
        if self.current.with_untracked(|s| *s != local) {
            self.current.set(local);
        }
    }
}
