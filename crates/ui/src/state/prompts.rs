//! Questions the engine is waiting on, oldest first. The prompt host shows the first.

use ferrofetch_shared::UserPrompt;
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct PromptStore {
    pub open: RwSignal<Vec<UserPrompt>>,
}

impl PromptStore {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(Vec::new()),
        }
    }

    /// Adds a prompt once; an event replayed after a snapshot load does not repeat it.
    pub fn add(&self, prompt: UserPrompt) {
        if self
            .open
            .with_untracked(|p| p.iter().all(|o| o.id != prompt.id))
        {
            self.open.update(|p| p.push(prompt));
        }
    }

    pub fn close(&self, id: u64) {
        if self.open.with_untracked(|p| p.iter().any(|o| o.id == id)) {
            self.open.update(|p| p.retain(|o| o.id != id));
        }
    }
}
