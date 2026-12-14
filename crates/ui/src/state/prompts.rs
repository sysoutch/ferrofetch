//! Questions the engine is waiting on, oldest first. The prompt host shows the first.
//! The rules (no duplicates, closing twice is harmless, a snapshot replaces the list)
//! are `ferrofetch_shared::view::open_prompts`, tested there.

use ferrofetch_shared::view::open_prompts::OpenPrompts;
use ferrofetch_shared::UserPrompt;
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct PromptStore {
    pub open: RwSignal<OpenPrompts>,
}

impl PromptStore {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(OpenPrompts::new()),
        }
    }

    /// A `Prompt` event.
    pub fn add(&self, prompt: UserPrompt) {
        self.open.maybe_update(|open| open.opened(prompt));
    }

    /// A `PromptClosed` event, or an answer the engine accepted.
    pub fn close(&self, id: u64) {
        self.open.maybe_update(|open| open.closed(id));
    }

    /// A snapshot's open questions: missed ones appear, closed ones go.
    pub fn replace(&self, from_snapshot: Vec<UserPrompt>) {
        self.open.maybe_update(|open| open.replace(from_snapshot));
    }
}
