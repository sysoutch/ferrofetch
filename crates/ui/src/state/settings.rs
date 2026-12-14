//! The engine's settings as the UI last heard them, and the one way to change them.

use ferrofetch_shared::Settings;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;

use super::notices;

#[derive(Clone, Copy)]
pub struct SettingsStore {
    pub current: RwSignal<Settings>,
}

impl SettingsStore {
    pub fn new() -> Self {
        Self {
            current: RwSignal::new(Settings::default()),
        }
    }

    /// Applies `edit` at once (theme, language and density switch without waiting for
    /// the engine) and sends the result through `update_settings`. The engine answers
    /// with `SettingsChanged`, which confirms it; if the call fails the old settings
    /// come back and the error is shown.
    pub fn change(&self, edit: impl FnOnce(&mut Settings)) {
        let before = self.current.get_untracked();
        let mut next = before.clone();
        edit(&mut next);
        if next == before {
            return;
        }
        self.current.set(next.clone());
        let current = self.current;
        spawn_local(async move {
            if let Err(error) = backend::update_settings(next).await {
                current.set(before);
                notices::action_failed(error);
            }
        });
    }
}
