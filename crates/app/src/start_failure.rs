//! A start that fails before there is a window. A release build has no console, so
//! standard error goes nowhere: the reason is written to a log file in the data folder
//! and, where the system has a call for it that needs nothing else, shown in a message
//! box. (Failures after the window exists use the dialog plugin, see `fail_start`.)

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The file in the data folder that start failures are appended to.
pub const LOG_FILE: &str = "start-failure.log";

const TITLE: &str = "Ferrofetch cannot start";

/// Where the app's data folder is when Tauri cannot be asked yet: the environment
/// override when it is set and not empty, else `<base>/<identifier>`, which is how Tauri
/// names it (`base` being the system's folder for application data).
pub fn data_dir_without_app(
    from_env: Option<OsString>,
    base: Option<PathBuf>,
    identifier: &str,
) -> Option<PathBuf> {
    match from_env.filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => base.map(|base| base.join(identifier)),
    }
}

/// The system's folder for application data, from the environment alone.
pub fn data_base() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    {
        var("APPDATA")
    }
    #[cfg(target_os = "macos")]
    {
        var("HOME").map(|home| home.join("Library").join("Application Support"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|home| home.join(".local").join("share")))
    }
}

/// Appends one line (seconds since 1970, then the message on one line) to the log in
/// `data_dir`, creating the folder if needed. Returns the log's path.
pub fn write_log(data_dir: &Path, message: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(LOG_FILE);
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let one_line = message.replace(['\r', '\n'], " ");
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(file, "{seconds} {one_line}")?;
    Ok(path)
}

/// Tells the user that the app cannot start and why: logged (when a data folder is
/// known), printed, and shown in a message box where the system has one to call. Blocks
/// until the box is closed. Never called from a test.
pub fn report(message: &str, data_dir: Option<&Path>) {
    let logged = data_dir.and_then(|dir| write_log(dir, message).ok());
    let text = match &logged {
        Some(path) => format!("{message}\n\nThis was also written to {}.", path.display()),
        None => message.to_string(),
    };
    eprintln!("{TITLE}: {text}");
    show(&text);
}

/// The system's own message box: the one call that works with no window, no event loop
/// and nothing else of the app running.
#[cfg(windows)]
fn show(text: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let wide = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect() };
    let (text, title) = (wide(text), wide(TITLE));
    // SAFETY: both strings are valid, NUL-terminated UTF-16 that outlive the call; a
    // null owner window is allowed.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

/// No such call without a further dependency on the other systems: the log file and
/// standard error (visible when started from a terminal) carry the message there.
#[cfg(not(windows))]
fn show(_text: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_is_the_override_or_the_systems_folder_plus_the_identifier() {
        let base = Some(PathBuf::from("base"));
        assert_eq!(
            data_dir_without_app(Some("custom".into()), base.clone(), "net.example.app"),
            Some(PathBuf::from("custom"))
        );
        assert_eq!(
            data_dir_without_app(Some("".into()), base.clone(), "net.example.app"),
            Some(PathBuf::from("base").join("net.example.app"))
        );
        assert_eq!(
            data_dir_without_app(None, base, "net.example.app"),
            Some(PathBuf::from("base").join("net.example.app"))
        );
        assert_eq!(data_dir_without_app(None, None, "net.example.app"), None);
    }

    #[test]
    fn failures_are_appended_one_line_each() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not yet there");
        let path = write_log(&folder, "first\nwith a second line").unwrap();
        assert_eq!(path, folder.join(LOG_FILE));
        write_log(&folder, "second").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(" first with a second line"), "{text}");
        assert!(lines[1].ends_with(" second"), "{text}");
        assert!(lines[0].split(' ').next().unwrap().parse::<u64>().is_ok(), "{text}");
    }

    #[test]
    fn a_log_that_cannot_be_written_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a file");
        std::fs::write(&file, "x").unwrap();
        assert!(write_log(&file, "message").is_err());
    }

    #[test]
    fn this_system_names_a_folder_for_application_data() {
        assert!(data_base().is_some_and(|base| base.is_absolute()));
    }
}
