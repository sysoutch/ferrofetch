//! The engine's settings as the UI shows them, and the one way to change them. The
//! sequencing (nothing before the engine reported its settings, one send at a time,
//! rebuilding a save the engine refused as stale, a failure that drops only its own
//! edits) is `ferrofetch_shared::view::settings_sync`, tested there; this file connects
//! it to the backend and to a signal.

use std::cell::RefCell;
use std::rc::Rc;

use ferrofetch_shared::view::settings_sync::SettingsSync;
use ferrofetch_shared::{Settings, SETTINGS_CHANGED_MEANWHILE};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::i18n::Key;

use super::notices::{self, ToastKind};
use super::proxy_ids::ProxyIds;
use super::{stores, LoadState};

thread_local! {
    /// The bookkeeping holds closures (`Rc`), so it lives beside the signal, not in it.
    static SYNC: RefCell<SettingsSync<Settings>> = RefCell::new(SettingsSync::new());
}

fn with_sync<T>(f: impl FnOnce(&mut SettingsSync<Settings>) -> T) -> T {
    SYNC.with(|sync| f(&mut sync.borrow_mut()))
}

#[derive(Clone, Copy)]
pub struct SettingsStore {
    /// What the UI shows: the engine's settings with the user's unconfirmed edits
    /// (defaults until the engine has reported them; nothing can be edited until then).
    pub current: RwSignal<Settings>,
    /// The settings the engine reported or confirmed saving, without the edits still
    /// waiting (defaults until the first report). For what has really happened, such as
    /// a proxy address the engine has taken over.
    pub confirmed: RwSignal<Settings>,
    /// No edit is waiting or on its way: `confirmed` is what the user last changed.
    pub settled: RwSignal<bool>,
    /// Which proxy ids were ever in use, fed from every settings this store publishes.
    proxy_ids: ProxyIds,
}

impl SettingsStore {
    pub fn new() -> Self {
        Self {
            current: RwSignal::new(Settings::default()),
            confirmed: RwSignal::new(Settings::default()),
            settled: RwSignal::new(true),
            proxy_ids: ProxyIds::new(),
        }
    }

    /// An id for a new proxy entry: one that no entry has, shown or confirmed, and that
    /// none had earlier in this session.
    pub fn new_proxy_id(&self) -> u64 {
        self.confirmed.with_untracked(|confirmed| {
            self.current.with_untracked(|shown| {
                self.proxy_ids
                    .next(&[&shown.connection.proxies, &confirmed.connection.proxies])
            })
        })
    }

    /// Whether settings controls may be used: only once the lists (and with them the
    /// engine's settings) are loaded. Tracked, for `disabled=`.
    pub fn editable(&self) -> bool {
        stores().load.with(|load| *load == LoadState::Ready)
    }

    /// Applies `edit` at once (theme, language and density switch without waiting) and
    /// sends the result through `update_settings` when no other send is under way.
    /// `edit` must set values decided by the caller, not flip them: it may be applied
    /// again on newer settings from the engine. Ignored before the engine reported its
    /// settings.
    pub fn change(&self, edit: impl Fn(&mut Settings) + 'static) {
        let send = with_sync(|sync| sync.edit(Rc::new(edit)));
        self.publish();
        if let Some(value) = send {
            self.send(value);
        }
    }

    /// The engine's settings arrived (`SettingsChanged` or a snapshot).
    pub fn engine_reported(&self, settings: Settings) {
        let send = with_sync(|sync| sync.engine_reported(settings));
        self.publish();
        if let Some(value) = send {
            self.send(value);
        }
    }

    /// Sends `first`, then whatever the bookkeeping asks for next, one at a time.
    fn send(&self, first: Settings) {
        let store = *self;
        spawn_local(async move {
            let mut next = Some(first);
            while let Some(value) = next.take() {
                next = match backend::update_settings(value).await {
                    Ok(()) => with_sync(|sync| sync.send_succeeded()),
                    Err(error) if error == SETTINGS_CHANGED_MEANWHILE => {
                        let after = with_sync(|sync| sync.send_refused());
                        if after.gave_up {
                            stores().notices.push(
                                ToastKind::Error,
                                Key::SettingsNotSaved,
                                Vec::new(),
                                false,
                            );
                        }
                        after.send
                    }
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
        let settled = with_sync(|sync| !sync.busy());
        if self.settled.get_untracked() != settled {
            self.settled.set(settled);
        }
        let confirmed = with_sync(|sync| sync.reported().cloned());
        if let Some(confirmed) = confirmed {
            self.proxy_ids.saw(&confirmed.connection.proxies);
            if self.confirmed.with_untracked(|s| *s != confirmed) {
                self.confirmed.set(confirmed);
            }
        }
        let Some(local) = with_sync(|sync| sync.local()) else {
            return;
        };
        self.proxy_ids.saw(&local.connection.proxies);
        if self.current.with_untracked(|s| *s != local) {
            self.current.set(local);
        }
    }
}
