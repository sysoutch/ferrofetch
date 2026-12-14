//! When each run-control button does something, following what the engine accepts in
//! each `RunState` (see `ferrofetch-core`'s `queue/control.rs`). A button the engine
//! would ignore is disabled rather than silently doing nothing.

use crate::RunState;

/// `start` requeues every hand-stopped link of the Downloads list and runs. It changes
/// something in every state except while already running with nothing stopped.
pub fn start_enabled(state: RunState, stopped_links: usize) -> bool {
    state != RunState::Running || stopped_links > 0
}

/// `set_paused(true)` only acts while running, `set_paused(false)` only while paused.
pub fn pause_enabled(state: RunState) -> bool {
    matches!(state, RunState::Running | RunState::Paused)
}

/// The pause button shows pressed while paused; pressing it then resumes.
pub fn pause_pressed(state: RunState) -> bool {
    state == RunState::Paused
}

/// `stop` ends every transfer and retry wait. In `Stopped` only links started by hand
/// (force start) can still be transferring, so it is offered then only if any are.
pub fn stop_enabled(state: RunState, transfers: usize) -> bool {
    state != RunState::Stopped || transfers > 0
}

/// `stop_after_current(true)` acts while running or paused, `(false)` while it waits.
pub fn stop_after_current_enabled(state: RunState) -> bool {
    state != RunState::Stopped
}

/// Shows pressed while the engine waits for the running downloads to end.
pub fn stop_after_current_pressed(state: RunState) -> bool {
    state == RunState::StoppingAfterCurrent
}

#[cfg(test)]
mod tests {
    use super::*;
    use RunState::{Paused, Running, Stopped, StoppingAfterCurrent};

    /// One row per run state: what each button looks like with nothing stopped by hand
    /// and nothing transferring, then with both.
    struct Row {
        state: RunState,
        start_idle: bool,
        start_with_stopped: bool,
        pause: bool,
        paused: bool,
        stop_idle: bool,
        stop_with_transfers: bool,
        after: bool,
        after_pressed: bool,
    }

    const TABLE: [Row; 4] = [
        Row {
            state: Stopped,
            start_idle: true,
            start_with_stopped: true,
            pause: false,
            paused: false,
            stop_idle: false,
            stop_with_transfers: true,
            after: false,
            after_pressed: false,
        },
        Row {
            state: Running,
            start_idle: false,
            start_with_stopped: true,
            pause: true,
            paused: false,
            stop_idle: true,
            stop_with_transfers: true,
            after: true,
            after_pressed: false,
        },
        Row {
            state: Paused,
            start_idle: true,
            start_with_stopped: true,
            pause: true,
            paused: true,
            stop_idle: true,
            stop_with_transfers: true,
            after: true,
            after_pressed: false,
        },
        Row {
            state: StoppingAfterCurrent,
            start_idle: true,
            start_with_stopped: true,
            pause: false,
            paused: false,
            stop_idle: true,
            stop_with_transfers: true,
            after: true,
            after_pressed: true,
        },
    ];

    #[test]
    fn every_button_in_every_run_state() {
        for row in TABLE {
            let s = row.state;
            assert_eq!(start_enabled(s, 0), row.start_idle, "start, {s:?}");
            assert_eq!(
                start_enabled(s, 2),
                row.start_with_stopped,
                "start with stopped, {s:?}"
            );
            assert_eq!(pause_enabled(s), row.pause, "pause, {s:?}");
            assert_eq!(pause_pressed(s), row.paused, "pause pressed, {s:?}");
            assert_eq!(stop_enabled(s, 0), row.stop_idle, "stop, {s:?}");
            assert_eq!(
                stop_enabled(s, 1),
                row.stop_with_transfers,
                "stop with transfers, {s:?}"
            );
            assert_eq!(
                stop_after_current_enabled(s),
                row.after,
                "after current, {s:?}"
            );
            assert_eq!(
                stop_after_current_pressed(s),
                row.after_pressed,
                "after current pressed, {s:?}"
            );
        }
    }
}
