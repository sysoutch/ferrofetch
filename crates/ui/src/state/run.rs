//! Whether the engine downloads, and which run controls it would act on right now. The
//! rules themselves live in `ferrofetch_shared::view::run_controls`, where they are
//! tested against every run state.

use ferrofetch_shared::view::run_controls;
use ferrofetch_shared::RunState;
use leptos::prelude::*;

use super::totals::Totals;

#[derive(Clone, Copy)]
pub struct RunStore {
    pub state: RwSignal<RunState>,
    /// The status-bar totals: how many links are transferring and stopped by hand.
    totals: RwSignal<Totals>,
}

impl RunStore {
    pub fn new(totals: RwSignal<Totals>) -> Self {
        Self {
            state: RwSignal::new(RunState::Stopped),
            totals,
        }
    }

    pub fn can_start(&self) -> bool {
        run_controls::start_enabled(self.state.get(), self.totals.with(|t| t.stopped))
    }

    pub fn can_pause(&self) -> bool {
        run_controls::pause_enabled(self.state.get())
    }

    pub fn is_paused(&self) -> bool {
        run_controls::pause_pressed(self.state.get())
    }

    pub fn can_stop(&self) -> bool {
        run_controls::stop_enabled(self.state.get(), self.totals.with(|t| t.running))
    }

    pub fn can_stop_after_current(&self) -> bool {
        run_controls::stop_after_current_enabled(self.state.get())
    }

    pub fn is_stopping_after_current(&self) -> bool {
        run_controls::stop_after_current_pressed(self.state.get())
    }
}
