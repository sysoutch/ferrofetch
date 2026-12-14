//! What values the settings may take, in one place: the settings pages and `set_key`
//! use `check_setting` to explain a refusal, and the engine (and the browser mock) run
//! `normalize_settings` on every settings value they load or are asked to save, so a
//! hand-edited `settings.json` with a zero or an absurd number cannot break them.

use std::fmt;

use serde_json::Value;

use super::keys::{choices, default_of};
use super::proxies::assign_proxy_ids;
use super::{default_user_agent, Settings};
use crate::paths::{is_absolute_folder, path_style, PathStyle};

/// The smallest and largest value a number setting may take, both included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub min: u64,
    pub max: u64,
}

impl Bounds {
    pub fn clamp(self, value: u64) -> u64 {
        value.clamp(self.min, self.max)
    }

    pub fn check(self, value: u64) -> Result<(), SettingProblem> {
        if value < self.min {
            Err(SettingProblem::Below(self.min))
        } else if value > self.max {
            Err(SettingProblem::Above(self.max))
        } else {
            Ok(())
        }
    }

    fn clamp_u32(self, value: u32) -> u32 {
        // Every bound of a `u32` setting fits a `u32`; the fallback is never taken.
        u32::try_from(self.clamp(u64::from(value))).unwrap_or(u32::MAX)
    }
}

/// Downloads running at once: one at least (none would never finish anything), and no
/// more than a home connection usefully splits.
pub const MAX_DOWNLOADS_BOUNDS: Bounds = Bounds { min: 1, max: 20 };
/// Downloads from one host at once.
pub const MAX_PER_HOST_BOUNDS: Bounds = Bounds { min: 1, max: 20 };
/// Connections for one file: beyond 16 servers start refusing or throttling.
pub const MAX_CHUNKS_BOUNDS: Bounds = Bounds { min: 1, max: 16 };
/// Retries after a failure: none is allowed (fail at once).
pub const MAX_RETRIES_BOUNDS: Bounds = Bounds { min: 0, max: 50 };
/// Connect and read timeouts in seconds: zero would fail every connection at once, and
/// past ten minutes a stalled server just holds a slot.
pub const TIMEOUT_BOUNDS: Bounds = Bounds { min: 1, max: 600 };
/// Link checks at once.
pub const CHECK_PARALLEL_BOUNDS: Bounds = Bounds { min: 1, max: 32 };
/// Link checks at once against one host.
pub const CHECK_PER_HOST_BOUNDS: Bounds = Bounds { min: 1, max: 16 };
/// A speed limit in bytes per second, when one is set: 1 KB/s at least (below that the
/// throttle's waits get longer than the read timeout), 1 TB/s at most.
pub const SPEED_LIMIT_BOUNDS: Bounds = Bounds {
    min: 1024,
    max: 1024 * 1024 * 1024 * 1024,
};
/// Longest user agent accepted; real ones are well under 200 characters.
pub const MAX_USER_AGENT_CHARS: usize = 512;
/// Longest host name DNS allows.
const MAX_HOST_CHARS: usize = 253;
/// Port 0 means "any port" to the system and cannot be connected to.
const PORT_BOUNDS: Bounds = Bounds {
    min: 1,
    max: u16::MAX as u64,
};

/// Why a value was refused. `Display` gives an English sentence (what `set_key`
/// answers); the settings pages show their own translated text for each case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingProblem {
    /// No setting has this key (or it is a list, changed on its own page).
    UnknownKey,
    /// The value is not of the setting's kind (text for a number, an unknown choice).
    WrongType,
    /// Smaller than the given minimum.
    Below(u64),
    /// Larger than the given maximum.
    Above(u64),
    /// Must not be empty.
    Empty,
    /// Longer than the given number of characters.
    TooLong(usize),
    /// Only plain characters (letters, digits, punctuation, spaces) are allowed.
    NotPlainText,
    /// A folder must be a full path of the system the engine runs on (`D:\Downloads`,
    /// `/home/me/Downloads`).
    NotAbsolute,
    /// A host name cannot contain spaces.
    HasSpaces,
}

impl fmt::Display for SettingProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingProblem::UnknownKey => write!(f, "There is no setting with this name."),
            SettingProblem::WrongType => write!(f, "This value does not fit the setting."),
            SettingProblem::Below(min) => write!(f, "The value must be at least {min}."),
            SettingProblem::Above(max) => write!(f, "The value must be at most {max}."),
            SettingProblem::Empty => write!(f, "The value must not be empty."),
            SettingProblem::TooLong(max) => {
                write!(f, "The value must be at most {max} characters long.")
            }
            SettingProblem::NotPlainText => write!(
                f,
                "Only letters, digits, punctuation and spaces are allowed."
            ),
            SettingProblem::NotAbsolute => {
                let example = path_style().unwrap_or(PathStyle::native()).example();
                write!(f, "The folder must be a full path, such as {example}.")
            }
            SettingProblem::HasSpaces => write!(f, "A host name cannot contain spaces."),
        }
    }
}

/// The bounds of a number setting, by key.
fn bounds_of(key: &str) -> Option<Bounds> {
    Some(match key {
        "general.max_downloads" => MAX_DOWNLOADS_BOUNDS,
        "general.max_per_host" => MAX_PER_HOST_BOUNDS,
        "general.max_chunks" => MAX_CHUNKS_BOUNDS,
        "general.max_retries" => MAX_RETRIES_BOUNDS,
        "general.speed_limit_bps" => SPEED_LIMIT_BOUNDS,
        "connection.connect_timeout_secs" | "connection.read_timeout_secs" => TIMEOUT_BOUNDS,
        "grabber.check_parallel" => CHECK_PARALLEL_BOUNDS,
        "grabber.check_per_host" => CHECK_PER_HOST_BOUNDS,
        _ => return None,
    })
}

/// Whether `value` may be stored under `key` (a key `all_keys` lists).
pub fn check_setting(key: &str, value: &Value) -> Result<(), SettingProblem> {
    let default = default_of(key).ok_or(SettingProblem::UnknownKey)?;
    match (&default, value) {
        (Value::Bool(_), Value::Bool(_)) => Ok(()),
        // A number setting, or the speed limit (unset by default): whole numbers only.
        (Value::Number(_) | Value::Null, Value::Number(number)) => {
            let whole = number.as_u64().ok_or(SettingProblem::WrongType)?;
            bounds_of(key).map_or(Ok(()), |bounds| bounds.check(whole))
        }
        // Only the speed limit is unset by default, and unset is allowed for it.
        (Value::Null, Value::Null) => Ok(()),
        (Value::String(_), Value::String(text)) => check_text(key, text),
        (Value::Object(_), Value::Object(_)) => {
            let allowed = choices(key).unwrap_or_default();
            if allowed.contains(value) {
                Ok(())
            } else {
                Err(SettingProblem::WrongType)
            }
        }
        _ => Err(SettingProblem::WrongType),
    }
}

fn check_text(key: &str, text: &str) -> Result<(), SettingProblem> {
    match key {
        "general.download_dir" => check_folder(text),
        "connection.user_agent" => check_user_agent(text),
        _ => Ok(()),
    }
}

/// A full folder path in the style of the system the engine runs on (`paths`). Empty
/// is refused: the engine would quietly keep the folder it has.
fn check_folder(text: &str) -> Result<(), SettingProblem> {
    check_folder_as(text, path_style())
}

fn check_folder_as(text: &str, style: Option<PathStyle>) -> Result<(), SettingProblem> {
    if text.is_empty() {
        return Err(SettingProblem::Empty);
    }
    if text.chars().any(char::is_control) {
        return Err(SettingProblem::NotPlainText);
    }
    if is_absolute_folder(text, style) {
        Ok(())
    } else {
        Err(SettingProblem::NotAbsolute)
    }
}

/// What an HTTP header accepts without surprises: visible ASCII and spaces, not blank,
/// not overly long.
fn check_user_agent(text: &str) -> Result<(), SettingProblem> {
    if text.trim().is_empty() {
        return Err(SettingProblem::Empty);
    }
    if text.chars().count() > MAX_USER_AGENT_CHARS {
        return Err(SettingProblem::TooLong(MAX_USER_AGENT_CHARS));
    }
    if !text.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
        return Err(SettingProblem::NotPlainText);
    }
    Ok(())
}

/// Every setting brought into range: numbers clamped to their bounds, a speed limit
/// below the minimum raised to it, an unusable user agent replaced by the default, a
/// download folder that is not a full path emptied (the engine then keeps or fills in
/// its own), and a proxy's host without surrounding blanks (an unusable entry stays, and
/// stays switched on if it was: see below). Values already in range, the other lists
/// and the revision are left alone.
pub fn normalize_settings(s: &mut Settings) {
    let general = &mut s.general;
    general.max_downloads = MAX_DOWNLOADS_BOUNDS.clamp_u32(general.max_downloads);
    general.max_per_host = MAX_PER_HOST_BOUNDS.clamp_u32(general.max_per_host);
    general.max_chunks = MAX_CHUNKS_BOUNDS.clamp_u32(general.max_chunks);
    general.max_retries = MAX_RETRIES_BOUNDS.clamp_u32(general.max_retries);
    general.speed_limit_bps = general
        .speed_limit_bps
        .map(|bps| SPEED_LIMIT_BOUNDS.clamp(bps));
    if check_folder(&general.download_dir).is_err() {
        general.download_dir.clear();
    }

    let connection = &mut s.connection;
    connection.connect_timeout_secs = TIMEOUT_BOUNDS.clamp(connection.connect_timeout_secs);
    connection.read_timeout_secs = TIMEOUT_BOUNDS.clamp(connection.read_timeout_secs);
    if check_user_agent(&connection.user_agent).is_err() {
        connection.user_agent = default_user_agent();
    }

    // An entry that cannot be used is kept as it is for the user to fix, switch
    // included: a proxy that is switched on means "not directly", and switching it off
    // here would quietly send the next download out without one (the engine fails it
    // with a reason instead). Only the host loses surrounding blanks, which never
    // belong to it.
    assign_proxy_ids(&mut connection.proxies);
    for proxy in &mut connection.proxies {
        proxy.host = proxy.host.trim().to_string();
    }

    let grabber = &mut s.grabber;
    grabber.check_parallel = CHECK_PARALLEL_BOUNDS.clamp_u32(grabber.check_parallel);
    grabber.check_per_host = CHECK_PER_HOST_BOUNDS.clamp_u32(grabber.check_per_host);
}

/// A proxy's host: not empty, no spaces, not absurdly long.
pub fn check_proxy_host(host: &str) -> Result<(), SettingProblem> {
    let host = host.trim();
    if host.is_empty() {
        return Err(SettingProblem::Empty);
    }
    if host.chars().any(char::is_whitespace) {
        return Err(SettingProblem::HasSpaces);
    }
    if host.chars().any(char::is_control) {
        return Err(SettingProblem::NotPlainText);
    }
    if host.chars().count() > MAX_HOST_CHARS {
        return Err(SettingProblem::TooLong(MAX_HOST_CHARS));
    }
    Ok(())
}

/// A proxy's port: 1 to 65535.
pub fn check_proxy_port(port: u64) -> Result<(), SettingProblem> {
    PORT_BOUNDS.check(port)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{all_keys, ProxyEntry, ProxyKind};
    use super::*;

    #[test]
    fn numbers_outside_their_bounds_are_refused_with_the_bound() {
        assert_eq!(
            check_setting("general.max_downloads", &json!(0)),
            Err(SettingProblem::Below(1))
        );
        assert_eq!(
            check_setting("general.max_downloads", &json!(21)),
            Err(SettingProblem::Above(20))
        );
        assert_eq!(check_setting("general.max_downloads", &json!(20)), Ok(()));
        assert_eq!(check_setting("general.max_retries", &json!(0)), Ok(()));
        assert_eq!(
            check_setting("connection.read_timeout_secs", &json!(0)),
            Err(SettingProblem::Below(1))
        );
        assert_eq!(
            check_setting("grabber.check_per_host", &json!(0)),
            Err(SettingProblem::Below(1))
        );
    }

    #[test]
    fn a_speed_limit_may_be_unset_but_not_tiny() {
        assert_eq!(
            check_setting("general.speed_limit_bps", &json!(null)),
            Ok(())
        );
        assert_eq!(
            check_setting("general.speed_limit_bps", &json!(10)),
            Err(SettingProblem::Below(1024))
        );
        assert_eq!(
            check_setting("general.speed_limit_bps", &json!(512 * 1024)),
            Ok(())
        );
    }

    #[test]
    fn texts_are_checked_for_what_the_engine_needs() {
        let ua = "connection.user_agent";
        assert_eq!(check_setting(ua, &json!("   ")), Err(SettingProblem::Empty));
        assert_eq!(
            check_setting(ua, &json!("Ferrofetch\n")),
            Err(SettingProblem::NotPlainText)
        );
        assert_eq!(
            check_setting(ua, &json!("x".repeat(MAX_USER_AGENT_CHARS + 1))),
            Err(SettingProblem::TooLong(MAX_USER_AGENT_CHARS))
        );
        assert_eq!(check_setting(ua, &json!("Mozilla/5.0 (Windows)")), Ok(()));

        let dir = "general.download_dir";
        assert_eq!(
            check_setting(dir, &json!("")),
            Err(SettingProblem::Empty),
            "a page cannot empty it: the engine would silently keep the old one"
        );
        let full = PathStyle::native().example();
        assert_eq!(check_setting(dir, &json!(full)), Ok(()));
        assert_eq!(
            check_setting(dir, &json!("Downloads")),
            Err(SettingProblem::NotAbsolute)
        );
    }

    #[test]
    fn a_folder_is_checked_in_the_style_of_the_system() {
        let (win, unix) = (Some(PathStyle::Windows), Some(PathStyle::Unix));
        for path in ["D:\\Downloads", "d:/x", "\\\\server\\share\\dl"] {
            assert_eq!(check_folder_as(path, win), Ok(()), "{path}");
            assert_eq!(check_folder_as(path, unix), Err(SettingProblem::NotAbsolute), "{path}");
        }
        for path in ["/home/me/Downloads", "/mnt/disk two"] {
            assert_eq!(check_folder_as(path, unix), Ok(()), "{path}");
            assert_eq!(check_folder_as(path, win), Err(SettingProblem::NotAbsolute), "{path}");
        }
        for style in [win, unix, None] {
            assert_eq!(check_folder_as("Downloads", style), Err(SettingProblem::NotAbsolute));
            assert_eq!(check_folder_as("D:relative", style), Err(SettingProblem::NotAbsolute));
            assert_eq!(check_folder_as("", style), Err(SettingProblem::Empty));
            assert_eq!(check_folder_as("/x\ny", style), Err(SettingProblem::NotPlainText));
        }
        // The page before the shell has said which system it is: either style passes,
        // and the engine has the last word.
        assert_eq!(check_folder_as("D:\\Downloads", None), Ok(()));
        assert_eq!(check_folder_as("/home/me", None), Ok(()));
    }

    #[test]
    fn kinds_and_keys_are_checked() {
        assert_eq!(
            check_setting("general.max_downloads", &json!("3")),
            Err(SettingProblem::WrongType)
        );
        assert_eq!(
            check_setting("general.max_downloads", &json!(-1)),
            Err(SettingProblem::WrongType)
        );
        assert_eq!(
            check_setting("tray.close_to_tray", &json!(1)),
            Err(SettingProblem::WrongType)
        );
        assert_eq!(
            check_setting("appearance.theme", &json!({"type": "purple"})),
            Err(SettingProblem::WrongType)
        );
        assert_eq!(
            check_setting("appearance.theme", &json!({"type": "dark"})),
            Ok(())
        );
        assert_eq!(
            check_setting("general.nothing", &json!(1)),
            Err(SettingProblem::UnknownKey)
        );
        assert_eq!(
            check_setting("revision", &json!(1)),
            Err(SettingProblem::UnknownKey)
        );
    }

    fn absurd() -> Settings {
        let mut s = Settings {
            revision: 41,
            ..Settings::default()
        };
        s.general.max_downloads = 0;
        s.general.max_per_host = u32::MAX;
        s.general.max_chunks = 0;
        s.general.max_retries = u32::MAX;
        s.general.speed_limit_bps = Some(1);
        s.general.download_dir = "relative\\folder".into();
        s.connection.connect_timeout_secs = 0;
        s.connection.read_timeout_secs = u64::MAX;
        s.connection.user_agent = "bad\r\nheader".into();
        s.grabber.check_parallel = 0;
        s.grabber.check_per_host = 0;
        s.extraction.passwords = vec!["keep".into()];
        s
    }

    #[test]
    fn normalize_brings_every_setting_into_range() {
        let mut s = absurd();
        normalize_settings(&mut s);
        for entry in all_keys(&s) {
            // An unusable folder is emptied for the engine to fill in; a page cannot
            // save an empty one.
            if entry.key == "general.download_dir" {
                assert_eq!(entry.value, json!(""));
                continue;
            }
            assert_eq!(
                check_setting(&entry.key, &entry.value),
                Ok(()),
                "{} = {}",
                entry.key,
                entry.value
            );
        }
        assert_eq!(s.general.max_downloads, 1);
        assert_eq!(s.general.max_per_host, 20);
        assert_eq!(s.general.max_chunks, 1);
        assert_eq!(s.general.max_retries, 50);
        assert_eq!(s.general.speed_limit_bps, Some(1024));
        assert_eq!(s.general.download_dir, "");
        assert_eq!(s.connection.connect_timeout_secs, 1);
        assert_eq!(s.connection.read_timeout_secs, 600);
        assert_eq!(s.connection.user_agent, default_user_agent());
        assert_eq!((s.grabber.check_parallel, s.grabber.check_per_host), (1, 1));
        assert_eq!(s.revision, 41, "bookkeeping is not a setting");
        assert_eq!(s.extraction.passwords, ["keep"], "lists are left alone");
    }

    #[test]
    fn normalize_leaves_valid_settings_as_they_are() {
        let mut s = Settings::default();
        normalize_settings(&mut s);
        assert_eq!(s, Settings::default());
        let mut custom = Settings::default();
        custom.general.max_downloads = 20;
        custom.general.max_retries = 0;
        custom.general.speed_limit_bps = Some(2048);
        custom.general.download_dir = PathStyle::native().example().into();
        custom.connection.user_agent = "Mozilla/5.0".into();
        let before = custom.clone();
        normalize_settings(&mut custom);
        assert_eq!(custom, before);
    }

    fn proxy(host: &str, port: u16) -> ProxyEntry {
        ProxyEntry {
            id: 0,
            enabled: true,
            kind: ProxyKind::Http,
            host: host.into(),
            port,
            username: None,
        }
    }

    #[test]
    fn unusable_proxies_are_kept_and_stay_switched_on() {
        let mut s = Settings::default();
        s.connection.proxies = vec![
            proxy("  good.example ", 8080),
            proxy("", 8080),
            proxy("bad host", 8080),
            proxy("ctrl\u{7}host", 8080),
            proxy("noport.example", 0),
        ];
        normalize_settings(&mut s);
        let got: Vec<(&str, u16, bool)> = s
            .connection
            .proxies
            .iter()
            .map(|p| (p.host.as_str(), p.port, p.enabled))
            .collect();
        let ids: Vec<u64> = s.connection.proxies.iter().map(|p| p.id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5], "a file without ids gets them");
        assert_eq!(
            got,
            [
                ("good.example", 8080, true),
                ("", 8080, true),
                ("bad host", 8080, true),
                ("ctrl\u{7}host", 8080, true),
                ("noport.example", 0, true),
            ]
        );
    }

    #[test]
    fn proxy_addresses_are_checked() {
        assert_eq!(check_proxy_host("proxy.example"), Ok(()));
        assert_eq!(check_proxy_host("  "), Err(SettingProblem::Empty));
        assert_eq!(check_proxy_host("a b"), Err(SettingProblem::HasSpaces));
        assert_eq!(check_proxy_port(0), Err(SettingProblem::Below(1)));
        assert_eq!(check_proxy_port(65_536), Err(SettingProblem::Above(65_535)));
        assert_eq!(check_proxy_port(8080), Ok(()));
        assert_eq!(
            check_proxy_host("bell\u{7}"),
            Err(SettingProblem::NotPlainText)
        );
        assert_eq!(
            check_proxy_host("tab\there"),
            Err(SettingProblem::HasSpaces)
        );
    }
}
