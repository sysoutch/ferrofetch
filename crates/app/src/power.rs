//! Putting the computer to sleep or shutting it down, behind a trait so nothing but a
//! release build can ever do it: debug builds log what they would run, tests record it.

use std::sync::Arc;

/// What the when-finished setting can ask of the operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Shutdown,
}

/// The program and its arguments for `action`, as Windows spells them.
pub fn command_line(action: PowerAction) -> (&'static str, &'static [&'static str]) {
    match action {
        PowerAction::Sleep => ("rundll32", &["powrprof.dll,SetSuspendState", "0,1,0"]),
        PowerAction::Shutdown => ("shutdown", &["/s", "/t", "0"]),
    }
}

/// Runs a power action. Called once, after the engine is shut down.
pub trait PowerExecutor: Send + Sync {
    fn run(&self, action: PowerAction) -> Result<(), String>;
}

/// The executor of this build: the real commands only in a release build.
pub fn executor() -> Arc<dyn PowerExecutor> {
    #[cfg(not(debug_assertions))]
    {
        Arc::new(system::SystemPower)
    }
    #[cfg(debug_assertions)]
    {
        Arc::new(LogOnly)
    }
}

/// Debug builds: says what a release build would run, and runs nothing.
#[cfg(debug_assertions)]
struct LogOnly;

#[cfg(debug_assertions)]
impl PowerExecutor for LogOnly {
    fn run(&self, action: PowerAction) -> Result<(), String> {
        let (program, args) = command_line(action);
        eprintln!(
            "Ferrofetch (debug build): when finished, a release build would run `{program} {}` now; nothing was run.",
            args.join(" ")
        );
        Ok(())
    }
}

#[cfg(not(debug_assertions))]
mod system {
    use super::{command_line, PowerAction, PowerExecutor};

    /// Release builds: starts the Windows command and does not wait for it (the machine
    /// is about to sleep or go down).
    pub struct SystemPower;

    impl PowerExecutor for SystemPower {
        fn run(&self, action: PowerAction) -> Result<(), String> {
            let (program, args) = command_line(action);
            std::process::Command::new(program)
                .args(args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("`{program}` could not be started: {e}"))
        }
    }
}

/// Remembers what it was asked to run, for tests.
#[cfg(test)]
#[derive(Default)]
pub struct RecordingPower {
    pub ran: std::sync::Mutex<Vec<PowerAction>>,
}

#[cfg(test)]
impl PowerExecutor for RecordingPower {
    fn run(&self, action: PowerAction) -> Result<(), String> {
        self.ran.lock().unwrap().push(action);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_are_the_ones_windows_knows() {
        assert_eq!(
            command_line(PowerAction::Sleep),
            ("rundll32", &["powrprof.dll,SetSuspendState", "0,1,0"][..])
        );
        assert_eq!(
            command_line(PowerAction::Shutdown),
            ("shutdown", &["/s", "/t", "0"][..])
        );
    }
}
