//! Putting the computer to sleep or shutting it down, behind a trait so nothing but a
//! release build can ever do it: debug builds log what they would run, tests record it.
//! No test build of any profile contains the real executor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the when-finished setting can ask of the operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Shutdown,
}

/// Extension of the programs in the Windows system folder.
const EXE_EXTENSION: &str = "exe";

/// The program and its arguments for `action`, as Windows spells them. Sleep is
/// `SetSuspendState(hibernate = 0, ...)`, which still hibernates on a machine where
/// hibernation is switched on: Windows decides, and that is what a user of it expects.
pub fn command_line(action: PowerAction) -> (&'static str, &'static [&'static str]) {
    match action {
        PowerAction::Sleep => ("rundll32", &["powrprof.dll,SetSuspendState", "0,1,0"]),
        PowerAction::Shutdown => ("shutdown", &["/s", "/t", "0"]),
    }
}

/// The full path of `action`'s program in `system_dir`. Never a bare name: a bare name
/// is looked up in the app's own folder first, where anything could be put.
pub fn program_path(system_dir: &Path, action: PowerAction) -> PathBuf {
    let (program, _) = command_line(action);
    system_dir.join(program).with_extension(EXE_EXTENSION)
}

/// The Windows system folder (`...\System32`), as Windows itself reports it.
#[cfg(windows)]
pub fn system_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    /// Room for any system folder path; Windows says how much it needs when short.
    const PATH_CAPACITY: usize = 512;
    let mut buffer = vec![0u16; PATH_CAPACITY];
    // SAFETY: the buffer is valid for `PATH_CAPACITY` u16s; Windows writes at most that.
    let written =
        unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), PATH_CAPACITY as u32) } as usize;
    if written == 0 || written >= PATH_CAPACITY {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..written])))
}

#[cfg(not(windows))]
pub fn system_dir() -> Option<PathBuf> {
    None
}

/// Runs a power action. Called once, after the engine is shut down.
pub trait PowerExecutor: Send + Sync {
    fn run(&self, action: PowerAction) -> Result<(), String>;
}

/// The executor of this build: the real commands only in a release build that is not
/// a test build. Integration tests (`crates/app/tests/*.rs`) link the library without
/// `cfg(test)`, so in release this is the real one there: such tests must never build
/// the when-finished control with this default; they pass `RecordingPower` (or their
/// own fake) through `OnFinishControl::with_executor`.
pub fn executor() -> Arc<dyn PowerExecutor> {
    #[cfg(all(not(debug_assertions), not(test)))]
    {
        Arc::new(system::SystemPower)
    }
    #[cfg(any(debug_assertions, test))]
    {
        Arc::new(LogOnly)
    }
}

/// Debug and test builds: says what a release build would run, and runs nothing.
#[cfg(any(debug_assertions, test))]
struct LogOnly;

#[cfg(any(debug_assertions, test))]
impl PowerExecutor for LogOnly {
    fn run(&self, action: PowerAction) -> Result<(), String> {
        let (_, args) = command_line(action);
        let program = system_dir()
            .map(|dir| program_path(&dir, action).display().to_string())
            .unwrap_or_else(|| "(no system folder)".into());
        eprintln!(
            "Ferrofetch (debug build): when finished, a release build would run `{program} {}` now; nothing was run.",
            args.join(" ")
        );
        Ok(())
    }
}

#[cfg(all(not(debug_assertions), not(test)))]
mod system {
    use super::{command_line, program_path, system_dir, PowerAction, PowerExecutor};

    /// Release builds: starts the Windows command from the system folder and does not
    /// wait for it (the machine is about to sleep or go down).
    pub struct SystemPower;

    impl PowerExecutor for SystemPower {
        fn run(&self, action: PowerAction) -> Result<(), String> {
            let dir = system_dir().ok_or("The Windows system folder is unknown.")?;
            let program = program_path(&dir, action);
            let (_, args) = command_line(action);
            std::process::Command::new(&program)
                .args(args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("`{}` could not be started: {e}", program.display()))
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

    #[test]
    fn the_programs_are_taken_from_the_system_folder_by_full_path() {
        let dir = Path::new("D:\\OS\\System32");
        assert_eq!(
            program_path(dir, PowerAction::Sleep),
            Path::new("D:\\OS\\System32\\rundll32.exe")
        );
        assert_eq!(
            program_path(dir, PowerAction::Shutdown),
            Path::new("D:\\OS\\System32\\shutdown.exe")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_its_system_folder() {
        // Only asks where the folder is; nothing is started.
        let dir = system_dir().expect("a system folder");
        assert!(dir.is_absolute(), "{dir:?}");
        assert!(dir.join("rundll32.exe").is_file(), "{dir:?}");
    }
}
