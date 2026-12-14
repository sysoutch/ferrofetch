//! The when-finished action (`general.on_finish`): what happens once every download of a
//! run is done. This part decides, from the engine's events; `on_finish/countdown.rs`
//! counts down, and `on_finish/control.rs` acts on the app.
//!
//! Rules, from the design: only the engine's "everything finished" notice counts (the
//! engine sends it only for a run that started something and ran out of work, never
//! after Stop); at most once per run; Sleep and Shutdown wait `ON_FINISH_COUNTDOWN_SECS`
//! for a cancel first; a new run, or the setting changed away, cancels a countdown.

pub mod control;
pub mod countdown;

use ferrofetch_shared::{EngineEvent, Notice, OnFinish, RunState};

use crate::power::PowerAction;

/// What the setting asks for when the notice arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Quit the app at once (through the normal bounded shutdown).
    Quit,
    /// Show the countdown, then run the action unless it was cancelled.
    Countdown(PowerAction),
}

/// What `on_finish` asks for when `notice` arrives; `None` for every other notice and
/// for `Nothing`.
pub fn decide(on_finish: OnFinish, notice: &Notice) -> Option<Decision> {
    if *notice != Notice::AllFinished {
        return None;
    }
    match on_finish {
        OnFinish::Nothing => None,
        OnFinish::Quit => Some(Decision::Quit),
        OnFinish::Sleep => Some(Decision::Countdown(PowerAction::Sleep)),
        OnFinish::Shutdown => Some(Decision::Countdown(PowerAction::Shutdown)),
    }
}

/// The `OnFinish` a countdown for `action` stands for (what the window is told).
pub fn setting_for(action: PowerAction) -> OnFinish {
    match action {
        PowerAction::Sleep => OnFinish::Sleep,
        PowerAction::Shutdown => OnFinish::Shutdown,
    }
}

/// What the shell does about one engine event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reaction {
    Nothing,
    Quit,
    StartCountdown(PowerAction),
    CancelCountdown,
}

/// Follows the runs: armed when a run starts, used up by its "everything finished".
#[derive(Debug, Default)]
pub struct FinishWatch {
    armed: bool,
}

impl FinishWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// The run state the engine had when the shell started following it (a run started
    /// at launch is a run too).
    pub fn starting_state(&mut self, state: RunState) {
        self.armed = runs(state);
    }

    /// `on_finish` is the setting now; `counting` the action of a countdown under way.
    pub fn on_event(
        &mut self,
        event: &EngineEvent,
        on_finish: OnFinish,
        counting: Option<PowerAction>,
    ) -> Reaction {
        match event {
            EngineEvent::RunStateChanged(state) => {
                let started = !self.armed && runs(*state);
                self.armed = runs(*state);
                // Downloads running again: the machine must not go down under them.
                if started && counting.is_some() {
                    Reaction::CancelCountdown
                } else {
                    Reaction::Nothing
                }
            }
            EngineEvent::Notice(notice) if self.armed => {
                let Some(decision) = decide(on_finish, notice) else {
                    return Reaction::Nothing;
                };
                self.armed = false;
                match decision {
                    Decision::Quit => Reaction::Quit,
                    Decision::Countdown(action) => Reaction::StartCountdown(action),
                }
            }
            EngineEvent::SettingsChanged(settings) => match counting {
                Some(action) if settings.general.on_finish != setting_for(action) => {
                    Reaction::CancelCountdown
                }
                _ => Reaction::Nothing,
            },
            _ => Reaction::Nothing,
        }
    }
}

/// States in which downloads are under way (the run has begun and not ended).
fn runs(state: RunState) -> bool {
    matches!(
        state,
        RunState::Running | RunState::Paused | RunState::StoppingAfterCurrent
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::Settings;

    fn finished(name: &str) -> Notice {
        Notice::PackageFinished { name: name.into() }
    }

    #[test]
    fn on_finish_decision() {
        assert_eq!(
            decide(OnFinish::Shutdown, &Notice::AllFinished),
            Some(Decision::Countdown(PowerAction::Shutdown))
        );
        assert_eq!(
            decide(OnFinish::Sleep, &Notice::AllFinished),
            Some(Decision::Countdown(PowerAction::Sleep))
        );
        assert_eq!(
            decide(OnFinish::Quit, &Notice::AllFinished),
            Some(Decision::Quit)
        );
        assert_eq!(decide(OnFinish::Nothing, &Notice::AllFinished), None);
        // Only "everything finished" counts.
        for setting in OnFinish::ALL {
            assert_eq!(decide(setting, &finished("p")), None, "{setting:?}");
            let failed = Notice::PackageFailed {
                name: "p".into(),
                reason: "gone".into(),
            };
            assert_eq!(decide(setting, &failed), None, "{setting:?}");
            let warning = Notice::Warning { text: "w".into() };
            assert_eq!(decide(setting, &warning), None, "{setting:?}");
        }
    }

    fn all_finished() -> EngineEvent {
        EngineEvent::Notice(Notice::AllFinished)
    }

    fn run_state(state: RunState) -> EngineEvent {
        EngineEvent::RunStateChanged(state)
    }

    #[test]
    fn a_run_acts_once_and_only_after_it_started() {
        let mut watch = FinishWatch::new();
        // Nothing ran: a stray notice does nothing.
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Shutdown, None),
            Reaction::Nothing
        );
        watch.on_event(&run_state(RunState::Running), OnFinish::Shutdown, None);
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Shutdown, None),
            Reaction::StartCountdown(PowerAction::Shutdown)
        );
        // The same run cannot ask twice.
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Shutdown, None),
            Reaction::Nothing
        );
        // A new run may.
        watch.on_event(&run_state(RunState::Running), OnFinish::Quit, None);
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Quit, None),
            Reaction::Quit
        );
    }

    #[test]
    fn a_run_stopped_by_hand_never_acts() {
        let mut watch = FinishWatch::new();
        watch.on_event(&run_state(RunState::Running), OnFinish::Shutdown, None);
        watch.on_event(&run_state(RunState::Stopped), OnFinish::Shutdown, None);
        // The engine sends no notice after Stop; even a late one finds the run over.
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Shutdown, None),
            Reaction::Nothing
        );
    }

    #[test]
    fn a_run_under_way_at_start_counts() {
        let mut watch = FinishWatch::new();
        watch.starting_state(RunState::Running);
        assert_eq!(
            watch.on_event(&all_finished(), OnFinish::Sleep, None),
            Reaction::StartCountdown(PowerAction::Sleep)
        );
    }

    #[test]
    fn a_new_run_or_another_setting_cancels_the_countdown() {
        let counting = Some(PowerAction::Shutdown);
        let mut watch = FinishWatch::new();
        assert_eq!(
            watch.on_event(&run_state(RunState::Running), OnFinish::Shutdown, counting),
            Reaction::CancelCountdown
        );
        let mut changed = Settings::default();
        changed.general.on_finish = OnFinish::Nothing;
        assert_eq!(
            watch.on_event(
                &EngineEvent::SettingsChanged(changed.clone().into()),
                OnFinish::Nothing,
                counting
            ),
            Reaction::CancelCountdown
        );
        // Another setting changed: the countdown goes on.
        changed.general.on_finish = OnFinish::Shutdown;
        assert_eq!(
            watch.on_event(
                &EngineEvent::SettingsChanged(changed.into()),
                OnFinish::Shutdown,
                counting
            ),
            Reaction::Nothing
        );
        // No countdown: nothing to cancel.
        assert_eq!(
            watch.on_event(&run_state(RunState::Stopped), OnFinish::Shutdown, None),
            Reaction::Nothing
        );
    }
}
