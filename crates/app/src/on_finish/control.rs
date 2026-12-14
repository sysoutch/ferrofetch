//! Acting on the when-finished decision: Quit at once, or the countdown (shown in the
//! window, which is brought up so the user can cancel), then the bounded shutdown, then
//! the power action through the build's executor (`power.rs`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ferrofetch_shared::{
    Countdown, EngineEvent, RunState, EVENT_COUNTDOWN, ON_FINISH_COUNTDOWN_SECS,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

use super::countdown::{count_down, Ended};
use super::{setting_for, FinishWatch, Reaction};
use crate::exit;
use crate::notify;
use crate::power::{self, PowerAction, PowerExecutor};
use crate::state::AppState;
use crate::window;

/// A countdown under way.
struct Counting {
    /// Tells this countdown from a later one, so an old task cannot clear a new one.
    id: u64,
    action: PowerAction,
    cancel: watch::Sender<bool>,
}

/// The shell's when-finished state, managed by Tauri.
pub struct OnFinishControl {
    watch: Mutex<FinishWatch>,
    counting: Mutex<Option<Counting>>,
    next_id: AtomicU64,
    executor: Arc<dyn PowerExecutor>,
}

impl OnFinishControl {
    pub fn new() -> Self {
        Self::with_executor(power::executor())
    }

    pub fn with_executor(executor: Arc<dyn PowerExecutor>) -> Self {
        Self {
            watch: Mutex::new(FinishWatch::new()),
            counting: Mutex::new(None),
            next_id: AtomicU64::new(1),
            executor,
        }
    }

    fn counting_action(&self) -> Option<PowerAction> {
        lock(&self.counting).as_ref().map(|c| c.action)
    }

    /// Ends the countdown with `id` (or any, for `None`); true when one was ended.
    fn stop_counting(&self, id: Option<u64>) -> bool {
        let mut counting = lock(&self.counting);
        let ours = counting
            .as_ref()
            .is_some_and(|c| id.is_none_or(|id| c.id == id));
        if !ours {
            return false;
        }
        if let Some(c) = counting.take() {
            c.cancel.send_replace(true);
        }
        true
    }
}

impl Default for OnFinishControl {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The run state the engine had when the shell began to follow it.
pub fn started(app: &AppHandle, state: RunState) {
    if let Some(control) = app.try_state::<OnFinishControl>() {
        lock(&control.watch).starting_state(state);
    }
}

/// Every engine event passes here (after the settings copy is up to date).
pub fn on_event(app: &AppHandle, event: &EngineEvent) {
    let Some(control) = app.try_state::<OnFinishControl>() else {
        return;
    };
    let on_finish = app.state::<AppState>().settings().general.on_finish;
    let counting = control.counting_action();
    let reaction = lock(&control.watch).on_event(event, on_finish, counting);
    match reaction {
        Reaction::Nothing => {}
        Reaction::Quit => exit::quit(app),
        Reaction::StartCountdown(action) => start_countdown(app, &control, action),
        Reaction::CancelCountdown => cancel(app),
    }
}

/// The window's Cancel (`cancel_on_finish`), or a new run, or the setting changed away.
/// Always tells the window, so a dialog left from an earlier countdown closes too.
pub fn cancel(app: &AppHandle) {
    if let Some(control) = app.try_state::<OnFinishControl>() {
        control.stop_counting(None);
    }
    emit(app, Countdown::NONE);
}

/// Registers a countdown for `action` and hands back its id and its cancel signal.
/// Refused, with the reason, when this machine cannot run the action (its program is
/// not there): then nothing is registered and nothing counts down. Asking first matters
/// because the action itself only runs after the engine is shut down, when a failure
/// could no longer be shown and the app would simply be gone.
fn begin_countdown(
    control: &OnFinishControl,
    action: PowerAction,
) -> Result<(u64, watch::Receiver<bool>), String> {
    control.stop_counting(None);
    control.executor.check(action)?;
    let id = control.next_id.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    *lock(&control.counting) = Some(Counting {
        id,
        action,
        cancel: cancel_tx,
    });
    Ok((id, cancel_rx))
}

fn start_countdown(app: &AppHandle, control: &OnFinishControl, action: PowerAction) {
    let (id, mut cancel_rx) = match begin_countdown(control, action) {
        Ok(started) => started,
        Err(reason) => {
            // The app keeps running; the user learns why nothing happens.
            emit(app, Countdown::NONE);
            notify::warn_action_refused(app, action, &reason);
            return;
        }
    };
    // A warning the user must not miss: the window comes up on top (from the tray, a
    // minimized button or behind other windows) without taking the keyboard from what
    // the user types in, the taskbar asks urgently, and a desktop notification says it
    // too (the taskbar may be hidden or on another screen).
    window::show(app, window::ShowBy::Warning);
    notify::warn_countdown(app, action, ON_FINISH_COUNTDOWN_SECS);
    let executor = Arc::clone(&control.executor);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let tick_app = app.clone();
        let job = countdown_then(
            action,
            ON_FINISH_COUNTDOWN_SECS,
            &mut cancel_rx,
            executor,
            move |left| {
                emit(
                    &tick_app,
                    Countdown {
                        action: setting_for(action),
                        seconds_left: left,
                    },
                );
            },
        )
        .await;
        // A cancel that came in at the very last moment has taken the countdown away:
        // then nothing runs, even though zero was reached.
        let still_ours = app
            .try_state::<OnFinishControl>()
            .is_some_and(|control| control.stop_counting(Some(id)));
        emit(&app, Countdown::NONE);
        if let (Some(job), true) = (job, still_ours) {
            exit::quit_then(&app, job);
        }
    });
}

/// Counts `seconds` down, calling `tick` each second. Elapsed: the job that runs `action`
/// through `executor` (to be run once the engine is down). Cancelled: `None`, and the
/// executor is never touched.
pub async fn countdown_then(
    action: PowerAction,
    seconds: u32,
    cancel: &mut watch::Receiver<bool>,
    executor: Arc<dyn PowerExecutor>,
    tick: impl FnMut(u32),
) -> Option<impl FnOnce() + Send + 'static> {
    match count_down(seconds, cancel, tick).await {
        Ended::Cancelled => None,
        Ended::Elapsed => Some(move || {
            if let Err(e) = executor.run(action) {
                eprintln!("Ferrofetch: the when-finished action failed: {e}");
            }
        }),
    }
}

fn emit(app: &AppHandle, countdown: Countdown) {
    if let Err(e) = app.emit(EVENT_COUNTDOWN, countdown) {
        eprintln!("The countdown could not be sent to the window: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::RecordingPower;

    #[tokio::test(start_paused = true)]
    async fn an_elapsed_countdown_runs_the_action_once_through_the_executor() {
        let recorder = Arc::new(RecordingPower::default());
        let (_tx, mut rx) = watch::channel(false);
        let job = countdown_then(PowerAction::Shutdown, 2, &mut rx, recorder.clone(), |_| {}).await;
        // Nothing runs before the caller has shut the engine down and runs the job.
        assert!(recorder.ran.lock().unwrap().is_empty());
        job.expect("elapsed")();
        assert_eq!(*recorder.ran.lock().unwrap(), [PowerAction::Shutdown]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_countdown_never_reaches_the_executor() {
        let recorder = Arc::new(RecordingPower::default());
        let (tx, mut rx) = watch::channel(false);
        tx.send_replace(true);
        let job = countdown_then(PowerAction::Sleep, 60, &mut rx, recorder.clone(), |_| {}).await;
        assert!(job.is_none());
        assert!(recorder.ran.lock().unwrap().is_empty());
    }

    #[test]
    fn an_action_this_machine_cannot_run_is_refused_before_anything_counts_down() {
        let refusing = RecordingPower {
            refusal: Some("The program for this was not found (/usr/bin/systemctl).".into()),
            ..RecordingPower::default()
        };
        let recorder = Arc::new(refusing);
        let control = OnFinishControl::with_executor(recorder.clone());
        let refused = begin_countdown(&control, PowerAction::Sleep).unwrap_err();
        assert!(refused.contains("systemctl"), "{refused}");
        assert_eq!(control.counting_action(), None, "no countdown was started");
        assert!(recorder.ran.lock().unwrap().is_empty());
    }

    #[test]
    fn an_action_this_machine_can_run_starts_its_countdown() {
        let control = OnFinishControl::with_executor(Arc::new(RecordingPower::default()));
        let (id, cancel) = begin_countdown(&control, PowerAction::Shutdown).unwrap();
        assert_eq!(control.counting_action(), Some(PowerAction::Shutdown));
        assert!(!*cancel.borrow());
        // A second one replaces the first, which is told to stop.
        let (next, _) = begin_countdown(&control, PowerAction::Sleep).unwrap();
        assert_ne!(next, id);
        assert!(*cancel.borrow());
        assert_eq!(control.counting_action(), Some(PowerAction::Sleep));
    }

    #[test]
    fn only_the_countdown_it_names_is_stopped() {
        let control = OnFinishControl::with_executor(Arc::new(RecordingPower::default()));
        let (tx, rx) = watch::channel(false);
        *lock(&control.counting) = Some(Counting {
            id: 7,
            action: PowerAction::Sleep,
            cancel: tx,
        });
        assert!(!control.stop_counting(Some(6)), "an older countdown's task");
        assert_eq!(control.counting_action(), Some(PowerAction::Sleep));
        assert!(control.stop_counting(Some(7)));
        assert!(*rx.borrow(), "told to stop");
        assert_eq!(control.counting_action(), None);
    }
}
