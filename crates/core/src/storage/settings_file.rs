//! `settings.json`: loaded forgivingly, saved atomically.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use ferrofetch_shared::Settings;

use super::{Result, StorageError};

const SETTINGS_FILE: &str = "settings.json";
const BROKEN_SUFFIX: &str = ".bad";
const TEMP_SUFFIX: &str = ".tmp";

/// A missing file gives defaults and writes nothing. A file that does not
/// parse gives defaults and is set aside as `settings.json.bad` so the user's
/// data is not lost to the next save.
pub fn load_settings(data_dir: &Path) -> Settings {
    let path = data_dir.join(SETTINGS_FILE);
    let Ok(text) = fs::read(&path) else {
        // Missing, or unreadable right now: either way nothing to set aside.
        return Settings::default();
    };
    match serde_json::from_slice(&text) {
        Ok(settings) => settings,
        Err(_) => {
            let bad = data_dir.join(format!("{SETTINGS_FILE}{BROKEN_SUFFIX}"));
            // Failing to keep the broken copy must not stop the app from starting.
            let _ = fs::remove_file(&bad);
            let _ = fs::rename(&path, &bad);
            Settings::default()
        }
    }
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
