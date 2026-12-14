//! `settings.json`: loaded forgivingly, saved atomically.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::Path;

use ferrofetch_shared::{Settings, FIRST_REVISION};

use super::{Result, StorageError};

const SETTINGS_FILE: &str = "settings.json";
const BROKEN_SUFFIX: &str = ".bad";
const TEMP_SUFFIX: &str = ".tmp";

/// What `load_settings` found. `warning` is for the user (show it once).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub warning: Option<String>,
}

/// A missing file gives defaults and writes nothing. A file that does not
/// parse is set aside as `settings.json.bad` and defaults are used, with a
/// warning. Any other failure (file locked, not a file, rename refused) is an
/// error and leaves the file as it was, so the caller cannot go on to
/// overwrite settings that might still be recoverable.
pub fn load_settings(data_dir: &Path) -> Result<LoadedSettings> {
    let path = data_dir.join(SETTINGS_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(LoadedSettings { settings: Settings::default(), warning: None });
        }
        Err(e) => {
            return Err(StorageError::Io(format!("cannot read {}: {e}", path.display())));
        }
    };
    if let Ok(mut settings) = serde_json::from_slice::<Settings>(&bytes) {
        // The revision counts the changes of one run; what an earlier run (or an
        // editor) left in the file says nothing about this one.
        settings.revision = FIRST_REVISION;
        return Ok(LoadedSettings { settings, warning: None });
    }
    // Plain rename: on Windows it replaces an older `.bad` atomically, so
    // there is no moment where neither copy exists.
    let bad = data_dir.join(format!("{SETTINGS_FILE}{BROKEN_SUFFIX}"));
    fs::rename(&path, &bad).map_err(|e| {
        StorageError::Io(format!(
            "{} could not be read and could not be set aside as {}: {e}",
            path.display(),
            bad.display()
        ))
    })?;
    Ok(LoadedSettings {
        settings: Settings::default(),
        warning: Some(format!(
            "The settings file {} could not be read. It was kept as {} and default settings are in use.",
            path.display(),
            bad.display()
        )),
    })
}

/// Temp file in the same folder (a rename across drives is not atomic),
/// flushed to disk, then renamed over the old file: a crash leaves either the
/// old or the new settings, never half of one.
pub fn save_settings(data_dir: &Path, settings: &Settings) -> Result<()> {
    let target = data_dir.join(SETTINGS_FILE);
    let temp = data_dir.join(format!("{SETTINGS_FILE}{TEMP_SUFFIX}"));
    let io = |what: &str, path: &Path, e: std::io::Error| {
        StorageError::Io(format!("cannot {what} {}: {e}", path.display()))
    };

    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| StorageError::Io(format!("cannot encode settings: {e}")))?;
    let write = || -> std::io::Result<()> {
        let mut file = File::create(&temp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&temp);
        return Err(io("write", &temp, e));
    }
    if let Err(e) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Err(io("replace", &target, e));
    }
    Ok(())
}
