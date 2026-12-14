//! Engine events on their way to the window, and to the shell's own reactions (tray,
//! notifications, when finished): one subscription serves both.

use ferrofetch_core::Engine;
use ferrofetch_shared::{EngineEvent, EVENT_ENGINE, EVENT_RESYNC};
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::reactions;

/// What one receive result means for the window. Used once, right where it is made, so
/// the size of the event variant costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq)]
pub enum Step {
    Send(EngineEvent),
    /// Events were missed: the window must reload the snapshot, then carry on.
    Resync,
    /// The engine is gone.
    Stop,
}

pub fn step(received: Result<EngineEvent, RecvError>) -> Step {
    match received {
        Ok(event) => Step::Send(event),
        Err(RecvError::Lagged(_)) => Step::Resync,
        Err(RecvError::Closed) => Step::Stop,
    }
}

/// Starts the one task that forwards the engine's events to the window. Subscribing
/// happens here, before any command can run, so the window's first snapshot is never
/// missing an event that came after it. The shell's own copy starts from a snapshot
/// taken after subscribing, for the same reason.
pub fn start_forwarding(app: &AppHandle, engine: &Engine) {
    let app = app.clone();
    let engine = engine.clone();
    let mut events: Receiver<EngineEvent> = engine.subscribe();
    tauri::async_runtime::spawn(async move {
        reactions::load(&app, &engine).await;
        loop {
            let delivered = match step(events.recv().await) {
                Step::Send(event) => {
                    reactions::on_event(&app, &event);
                    app.emit(EVENT_ENGINE, event)
                }
                Step::Resync => {
                    reactions::load(&app, &engine).await;
                    app.emit(EVENT_RESYNC, ())
                }
                Step::Stop => break,
            };
            if let Err(e) = delivered {
                eprintln!("An engine event could not be sent to the window: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::RunState;

    #[test]
    fn missed_events_ask_the_window_to_resync_and_a_closed_channel_ends_the_task() {
        assert_eq!(step(Err(RecvError::Lagged(5))), Step::Resync);
        assert_eq!(step(Err(RecvError::Closed)), Step::Stop);
        let event = EngineEvent::RunStateChanged(RunState::Running);
        assert_eq!(step(Ok(event.clone())), Step::Send(event));
    }
}
