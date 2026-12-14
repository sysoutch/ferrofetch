//! Whether the engine downloads, and which run controls make sense in each state.

use ferrofetch_shared::RunState;
use leptos::prelude::*;

#[derive(Clone, Copy)]
pub struct RunStore {
    pub state: RwSignal<RunState>,
}

impl RunStore {
    pub fn new() -> Self {
        Self {
            state: RwSignal::new(RunState::Stopped),
        }
    }

    /// Start makes sense whenever downloads are not already running unrestricted.
    pub fn can_start(&self) -> bool {
        self.state.get() != RunState::Running
    }

    /// Pause (and un-pause) only while a run is under way.
    pub fn can_pause(&self) -> bool {
        self.state.get() != RunState::Stopped
    }

    pub fn is_paused(&self) -> bool {
        self.state.get() == RunState::Paused
    }

    pub fn can_stop(&self) -> bool {
        self.state.get() != RunState::Stopped
    }

    /// "Stop after current" can be turned on while running and off again while it waits.
    pub fn can_stop_after_current(&self) -> bool {
        matches!(
            self.state.get(),
            RunState::Running | RunState::StoppingAfterCurrent
        )
    }

    pub fn is_stopping_after_current(&self) -> bool {
        self.state.get() == RunState::StoppingAfterCurrent
    }
}
