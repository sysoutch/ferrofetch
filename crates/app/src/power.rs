//! Putting the computer to sleep or shutting it down, behind a trait so nothing but a
//! release build can ever do it: debug builds log what they would run, tests record it.
//! No test build of any profile contains the real executor.
//!
//! Which program does it is plain data per system (`candidates`), compiled and tested on
//! every system; only "which system is this" and "where is the Windows system folder"
//! differ by build. A program is always named by its full path, never looked up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the when-finished setting can ask of the operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Shutdown,
}

/// The systems whose commands are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    MacOs,
}

impl Platform {
    /// The system this build runs on; `None` for one whose commands are not known.
    pub const fn current() -> Option<Platform> {
        if cfg!(target_os = "windows") {
            Some(Platform::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Platform::Linux)
        } else if cfg!(target_os = "macos") {
            Some(Platform::MacOs)
        } else {
            None
        }
    }
}

/// One program to start, by full path, with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerCommand {
    pub program: PathBuf,
    pub args: Vec<&'static str>,
}

impl PowerCommand {
    fn new(program: PathBuf, args: &[&'static str]) -> PowerCommand {
        PowerCommand { program, args: args.to_vec() }
    }

    /// The command as one line, for messages.
    pub fn line(&self) -> String {
        format!("{} {}", self.program.display(), self.args.join(" "))
    }
}

/// Extension of the programs in the Windows system folder.
const WINDOWS_EXE: &str = "exe";
/// Windows: `SetSuspendState(hibernate = 0, ...)`, which still hibernates on a machine
/// where hibernation is switched on: Windows decides, and that is what a user expects.
const WINDOWS_SLEEP: (&str, &[&str]) = ("rundll32", &["powrprof.dll,SetSuspendState", "0,1,0"]);
const WINDOWS_SHUTDOWN: (&str, &[&str]) = ("shutdown", &["/s", "/t", "0"]);

/// Linux: systemd's own tool, where distributions keep it (merged `/usr`, or not).
const LINUX_SYSTEMCTL: [&str; 2] = ["/usr/bin/systemctl", "/bin/systemctl"];
const LINUX_SLEEP: &[&str] = &["suspend"];
const LINUX_SHUTDOWN: &[&str] = &["poweroff"];

/// macOS: sleep through the power manager's tool, shutdown by asking System Events (the
/// way the Apple menu does, so open documents can still object).
const MACOS_PMSET: &str = "/usr/bin/pmset";
const MACOS_SLEEP: &[&str] = &["sleepnow"];
const MACOS_OSASCRIPT: &str = "/usr/bin/osascript";
const MACOS_SHUTDOWN: &[&str] = &["-e", "tell application \"System Events\" to shut down"];

/// Every spelling of `action` on `platform`, most usual first. `windows_system_dir` is
/// where Windows keeps its programs (`system_dir`); without it Windows has none. Never
/// a bare program name: that would be looked up in the app's own folder first, where
/// anything could be put.
pub fn candidates(
    platform: Platform,
    action: PowerAction,
    windows_system_dir: Option<&Path>,
) -> Vec<PowerCommand> {
    match platform {
        Platform::Windows => {
            let (program, args) = match action {
                PowerAction::Sleep => WINDOWS_SLEEP,
                PowerAction::Shutdown => WINDOWS_SHUTDOWN,
            };
            windows_system_dir
                .map(|dir| PowerCommand::new(dir.join(program).with_extension(WINDOWS_EXE), args))
                .into_iter()
                .collect()
        }
        Platform::Linux => {
            let args = match action {
                PowerAction::Sleep => LINUX_SLEEP,
                PowerAction::Shutdown => LINUX_SHUTDOWN,
            };
            LINUX_SYSTEMCTL.iter().map(|program| PowerCommand::new(PathBuf::from(program), args)).collect()
        }
        Platform::MacOs => {
            let (program, args) = match action {
                PowerAction::Sleep => (MACOS_PMSET, MACOS_SLEEP),
                PowerAction::Shutdown => (MACOS_OSASCRIPT, MACOS_SHUTDOWN),
            };
            vec![PowerCommand::new(PathBuf::from(program), args)]
        }
    }
}

/// The command for `action` here: the first candidate whose program `exists`. An error
/// (worded for the user) when the system is not known or the program is not there; then
/// the action is refused before any countdown starts.
pub fn resolve(
    platform: Option<Platform>,
    action: PowerAction,
    windows_system_dir: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Result<PowerCommand, String> {
    let Some(platform) = platform else {
        return Err("Ferrofetch does not know how to do this on this system.".into());
    };
    let tried = candidates(platform, action, windows_system_dir);
    let names: Vec<String> = tried.iter().map(|c| c.program.display().to_string()).collect();
    tried.into_iter().find(|c| exists(&c.program)).ok_or_else(|| match names.is_empty() {
        true => "The system folder with the program for this is unknown.".to_string(),
        false => format!("The program for this was not found ({}).", names.join(", ")),
    })
}

/// `resolve` for this machine: its system, its system folder, its files. Only looks;
/// starts nothing.
pub fn command_here(action: PowerAction) -> Result<PowerCommand, String> {
    resolve(Platform::current(), action, system_dir().as_deref(), |program| program.is_file())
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

/// Only Windows has one; the other systems' programs have fixed paths.
#[cfg(not(windows))]
pub fn system_dir() -> Option<PathBuf> {
    None
}

/// Runs a power action. `run` is called once, after the engine is shut down.
pub trait PowerExecutor: Send + Sync {
    /// Whether `action` can be run on this machine; the error says why not, for the
    /// user. Asked before the countdown starts, so an action that cannot run is refused
    /// while the app is still running, not found out after it has shut its engine down.
    fn check(&self, action: PowerAction) -> Result<(), String>;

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
    fn check(&self, action: PowerAction) -> Result<(), String> {
        command_here(action).map(|_| ())
    }

    fn run(&self, action: PowerAction) -> Result<(), String> {
        let line = command_here(action).map(|c| c.line()).unwrap_or_else(|why| format!("(nothing: {why})"));
        eprintln!(
            "Ferrofetch (debug build): when finished, a release build would run `{line}` now; nothing was run."
        );
        Ok(())
    }
}

#[cfg(all(not(debug_assertions), not(test)))]
mod system {
    use super::{command_here, PowerAction, PowerExecutor};

    /// Release builds: starts the system's command by its full path and does not wait
    /// for it (the machine is about to sleep or go down).
    pub struct SystemPower;

    impl PowerExecutor for SystemPower {
        fn check(&self, action: PowerAction) -> Result<(), String> {
            command_here(action).map(|_| ())
        }

        fn run(&self, action: PowerAction) -> Result<(), String> {
            let command = command_here(action)?;
            std::process::Command::new(&command.program)
                .args(&command.args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("`{}` could not be started: {e}", command.program.display()))
        }
    }
}

/// Remembers what it was asked to run, for tests; refuses when told to.
#[cfg(test)]
#[derive(Default)]
pub struct RecordingPower {
    pub ran: std::sync::Mutex<Vec<PowerAction>>,
    /// `Some(reason)`: `check` refuses every action with it.
    pub refusal: Option<String>,
}

#[cfg(test)]
impl PowerExecutor for RecordingPower {
    fn check(&self, _action: PowerAction) -> Result<(), String> {
        self.refusal.clone().map_or(Ok(()), Err)
    }

    fn run(&self, action: PowerAction) -> Result<(), String> {
        self.ran.lock().unwrap().push(action);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(platform: Platform, action: PowerAction, dir: Option<&Path>) -> Vec<(PathBuf, Vec<&'static str>)> {
        candidates(platform, action, dir).into_iter().map(|c| (c.program, c.args)).collect()
    }

    #[test]
    fn windows_runs_its_programs_from_the_system_folder_by_full_path() {
        let dir = Path::new("D:\\OS\\System32");
        assert_eq!(
            lines(Platform::Windows, PowerAction::Sleep, Some(dir)),
            [(dir.join("rundll32.exe"), vec!["powrprof.dll,SetSuspendState", "0,1,0"])]
        );
        assert_eq!(
            lines(Platform::Windows, PowerAction::Shutdown, Some(dir)),
            [(dir.join("shutdown.exe"), vec!["/s", "/t", "0"])]
        );
        // Without the system folder there is nothing to run, and never a bare name.
        assert!(candidates(Platform::Windows, PowerAction::Sleep, None).is_empty());
    }

    #[test]
    fn linux_asks_systemd_from_either_place_it_is_kept() {
        assert_eq!(
            lines(Platform::Linux, PowerAction::Sleep, None),
            [
                (PathBuf::from("/usr/bin/systemctl"), vec!["suspend"]),
                (PathBuf::from("/bin/systemctl"), vec!["suspend"]),
            ]
        );
        assert_eq!(
            lines(Platform::Linux, PowerAction::Shutdown, None),
            [
                (PathBuf::from("/usr/bin/systemctl"), vec!["poweroff"]),
                (PathBuf::from("/bin/systemctl"), vec!["poweroff"]),
            ]
        );
    }

    #[test]
    fn macos_sleeps_through_pmset_and_shuts_down_through_system_events() {
        assert_eq!(
            lines(Platform::MacOs, PowerAction::Sleep, None),
            [(PathBuf::from("/usr/bin/pmset"), vec!["sleepnow"])]
        );
        assert_eq!(
            lines(Platform::MacOs, PowerAction::Shutdown, None),
            [(
                PathBuf::from("/usr/bin/osascript"),
                vec!["-e", "tell application \"System Events\" to shut down"]
            )]
        );
    }

    #[test]
    fn every_program_is_named_by_a_full_path() {
        let dir = Path::new(if cfg!(windows) { "C:\\Windows\\System32" } else { "/windows/system32" });
        for platform in [Platform::Windows, Platform::Linux, Platform::MacOs] {
            for action in [PowerAction::Sleep, PowerAction::Shutdown] {
                for command in candidates(platform, action, Some(dir)) {
                    let text = command.program.display().to_string();
                    let full = text.starts_with('/') || text.contains(":\\");
                    assert!(full, "{platform:?} {action:?}: {text}");
                    assert!(!command.args.is_empty());
                }
            }
        }
    }

    #[test]
    fn the_first_program_that_exists_is_the_one_to_run() {
        let only_bin = |program: &Path| program == Path::new("/bin/systemctl");
        let command = resolve(Some(Platform::Linux), PowerAction::Sleep, None, only_bin).unwrap();
        assert_eq!(command.program, Path::new("/bin/systemctl"));
        assert_eq!(command.line(), format!("{} suspend", Path::new("/bin/systemctl").display()));
        let both = resolve(Some(Platform::Linux), PowerAction::Shutdown, None, |_| true).unwrap();
        assert_eq!(both.program, Path::new("/usr/bin/systemctl"));
    }

    #[test]
    fn a_missing_program_or_an_unknown_system_is_refused_with_a_reason() {
        let missing = resolve(Some(Platform::Linux), PowerAction::Sleep, None, |_| false).unwrap_err();
        assert!(missing.contains("/usr/bin/systemctl") && missing.contains("/bin/systemctl"), "{missing}");
        let no_pmset = resolve(Some(Platform::MacOs), PowerAction::Sleep, None, |_| false).unwrap_err();
        assert!(no_pmset.contains("/usr/bin/pmset"), "{no_pmset}");
        let no_dir = resolve(Some(Platform::Windows), PowerAction::Shutdown, None, |_| true).unwrap_err();
        assert!(no_dir.contains("system folder"), "{no_dir}");
        let unknown = resolve(None, PowerAction::Shutdown, None, |_| true).unwrap_err();
        assert!(unknown.contains("this system"), "{unknown}");
    }

    #[test]
    fn this_build_knows_its_system() {
        // Tests run on the three systems the app ships for.
        assert!(Platform::current().is_some());
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_its_system_folder_and_the_programs_are_there() {
        // Only asks where things are; nothing is started.
        let dir = system_dir().expect("a system folder");
        assert!(dir.is_absolute(), "{dir:?}");
        for action in [PowerAction::Sleep, PowerAction::Shutdown] {
            let command = command_here(action).expect("the program is there");
            assert!(command.program.starts_with(&dir), "{:?}", command.program);
        }
    }
}
