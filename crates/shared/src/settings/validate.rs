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
/// Video hosts kept: a list for a few sites, not a block list.
pub const MAX_VIDEO_HOSTS: usize = 200;
/// Subtitle languages kept: every one is passed to the tool as a pattern.
pub const MAX_SUBTITLE_LANGUAGES: usize = 20;
/// Characters that end a host name in a URL, so none can be part of a listed host.
const NOT_IN_HOST: &[char] = &['/', ':', '@', '?', '#'];
/// A language code's first part (`en`, `pot`): two or three letters.
const LANGUAGE_MAIN_CHARS: std::ops::RangeInclusive<usize> = 2..=3;
/// What may follow it (`BR`, `Hans`): two to eight letters or digits, at most twice.
const LANGUAGE_SUBTAG_CHARS: std::ops::RangeInclusive<usize> = 2..=8;
const LANGUAGE_MAX_SUBTAGS: usize = 2;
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
    /// A program must be a full path to its file.
    NotFullFilePath,
    /// A host list entry is a host name only: no scheme, port, path or login.
    NotHostName,
    /// Not a language code such as `en` or `pt-BR`.
    NotLanguageCode,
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
            SettingProblem::NotFullFilePath => write!(
                f,
                "The program must be a full path, such as C:\\Tools\\yt-dlp.exe."
            ),
            SettingProblem::NotHostName => write!(
                f,
                "Enter a host name only, such as video.example, without https:// or a path."
            ),
            SettingProblem::NotLanguageCode => {
                write!(f, "Enter a language code such as en or pt-BR.")
            }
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
        "video.tool_path" | "video.ffmpeg_path" => check_program_path(text),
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

/// A program's full path, or empty for "not set". Judged by the text alone, in either
/// path style (`C:\Tools\yt-dlp.exe`, `/usr/bin/yt-dlp`), whatever system this runs on:
/// unlike a folder, a program path is only ever used by the engine, which has the last
/// word when it starts it, and the same settings file may be read on another system.
pub fn check_program_path(text: &str) -> Result<(), SettingProblem> {
    if text.is_empty() {
        return Ok(());
    }
    if text.chars().any(char::is_control) {
        return Err(SettingProblem::NotPlainText);
    }
    if is_absolute_folder(text, None) {
        Ok(())
    } else {
        Err(SettingProblem::NotFullFilePath)
    }
}

/// A host of the video list: what a proxy host allows, and nothing that would make it
/// more than a name (a scheme, port, path, query, login), not starting with `-` or `.`.
pub fn check_video_host(host: &str) -> Result<(), SettingProblem> {
    check_proxy_host(host)?;
    if host.trim() != host {
        return Err(SettingProblem::HasSpaces);
    }
    if host.contains(NOT_IN_HOST) || host.starts_with(['-', '.']) {
        return Err(SettingProblem::NotHostName);
    }
    Ok(())
}

/// A subtitle language as the tool takes it: two or three letters, then up to two
/// parts of two to eight letters or digits, joined by `-` (`en`, `pt-BR`, `zh-Hans`).
/// The strict shape also keeps a value from ever being read as an option.
pub fn check_subtitle_language(code: &str) -> Result<(), SettingProblem> {
    let mut parts = code.split('-');
    let main_ok = parts.next().is_some_and(|main| {
        LANGUAGE_MAIN_CHARS.contains(&main.len()) && main.bytes().all(|b| b.is_ascii_alphabetic())
    });
    let subtags: Vec<&str> = parts.collect();
    let subtags_ok = subtags.len() <= LANGUAGE_MAX_SUBTAGS
        && subtags.iter().all(|tag| {
            LANGUAGE_SUBTAG_CHARS.contains(&tag.len())
                && tag.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    if main_ok && subtags_ok {
        Ok(())
    } else {
        Err(SettingProblem::NotLanguageCode)
    }
}

/// `items` trimmed, the unusable ones and the repeats dropped, cut to `max`.
fn cleaned_list(
    items: &mut Vec<String>,
    max: usize,
    lower_case: bool,
    check: fn(&str) -> Result<(), SettingProblem>,
) {
    let mut kept: Vec<String> = Vec::new();
    for item in items.iter() {
        let item = item.trim();
        let item = if lower_case {
            item.to_ascii_lowercase()
        } else {
            item.to_string()
        };
        if check(&item).is_ok() && !kept.contains(&item) {
            kept.push(item);
        }
        // The first `max` good ones stay; a huge list is not looked through to the end
        // (`contains` above makes each further item cost the whole kept list).
        if kept.len() == max {
            break;
        }
    }
    *items = kept;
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
/// its own), the video group's paths emptied when not a full path and its lists tidied
/// (trimmed, unusable and repeated entries dropped, cut to a limit), and a proxy's host
/// without surrounding blanks (an unusable entry stays, and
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

    let video = &mut s.video;
    for path in [&mut video.tool_path, &mut video.ffmpeg_path] {
        // Trimmed here, once: the version shown and every run of the program then use
        // exactly the same path.
        *path = path.trim().to_string();
        if check_program_path(path).is_err() {
            path.clear();
        }
    }
    cleaned_list(&mut video.hosts, MAX_VIDEO_HOSTS, true, check_video_host);
    cleaned_list(
        &mut video.subtitle_languages,
        MAX_SUBTITLE_LANGUAGES,
        false,
        check_subtitle_language,
    );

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

    use super::super::keys::set_key;
    use super::super::DEFAULT_VIDEO_HOSTS;
    use super::super::{all_keys, ProxyEntry, ProxyKind, VideoQuality};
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

    #[test]
    fn program_paths_must_be_full() {
        for ok in [
            "",
            "C:\\Tools\\yt-dlp.exe",
            "d:/t/yt-dlp.exe",
            "\\\\nas\\t\\yt-dlp.exe",
            "/usr/bin/yt-dlp",
        ] {
            assert!(check_program_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "yt-dlp",
            "yt-dlp.exe",
            ".\\yt-dlp.exe",
            "tools\\yt-dlp.exe",
            "C:yt-dlp.exe",
            "C:\\a\nb",
        ] {
            assert!(check_program_path(bad).is_err(), "{bad}");
        }
        assert!(set_key(&mut Settings::default(), "video.tool_path", json!("yt-dlp.exe")).is_err());
        assert!(set_key(&mut Settings::default(), "video.ffmpeg_path", json!("ffmpeg")).is_err());
    }

    #[test]
    fn video_hosts_are_host_names_only() {
        for ok in ["video.example", "127.0.0.1", "a-b.example"] {
            assert!(check_video_host(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "https://video.example",
            "video.example/watch",
            "a b",
            "-x.example",
            "video.example:8080",
            ".example",
            "u@video.example",
            "video.example?x",
            "video.example#x",
        ] {
            assert!(check_video_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn subtitle_languages_are_codes() {
        for ok in ["en", "de", "pt-BR", "zh-Hans"] {
            assert!(check_subtitle_language(ok).is_ok(), "{ok}");
        }
        for bad in ["", "e", "--exec=x", "-en", "en,de", "en de", "en;rm", "english"] {
            assert!(check_subtitle_language(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn video_quality_is_a_choice() {
        assert_eq!(check_setting("video.quality", &json!({"type": "best"})), Ok(()));
        for choice in ["up_to_1080", "up_to_720"] {
            assert_eq!(check_setting("video.quality", &json!({"type": choice})), Ok(()));
        }
        // The spelling before the values were written out is not one.
        assert!(check_setting("video.quality", &json!({"type": "up_to1080"})).is_err());
        assert_eq!(
            serde_json::to_value(VideoQuality::UpTo720).unwrap(),
            json!({"type": "up_to_720"})
        );
        assert!(check_setting("video.quality", &json!({"type": "8k"})).is_err());
    }

    #[test]
    fn normalize_cleans_the_video_group() {
        let mut s = Settings::default();
        s.video.tool_path = "yt-dlp".into();
        s.video.ffmpeg_path = " /opt/ffmpeg\t".into();
        s.video.hosts = vec![
            " Video.Example ".into(),
            "video.example".into(),
            "https://x".into(),
            String::new(),
        ];
        s.video.subtitle_languages = vec!["en".into(), "EN,de".into(), "en".into()];
        normalize_settings(&mut s);
        assert_eq!(s.video.tool_path, "");
        assert_eq!(s.video.ffmpeg_path, "/opt/ffmpeg");
        assert_eq!(s.video.hosts, ["video.example"]);
        assert_eq!(s.video.subtitle_languages, ["en"]);

        s.video.hosts = (0..300).map(|n| format!("h{n}.example")).collect();
        // Thirty valid two-letter codes: "aa", "ab", ... "bd".
        let letter = |n: u8| char::from(b'a' + n);
        let codes: Vec<String> = (0..30u8).map(|n| format!("{}{}", letter(n / 26), letter(n % 26))).collect();
        assert!(codes.iter().all(|c| check_subtitle_language(c).is_ok()), "{codes:?}");
        s.video.subtitle_languages = codes.clone();
        normalize_settings(&mut s);
        assert_eq!(s.video.hosts.len(), MAX_VIDEO_HOSTS);
        assert_eq!(s.video.hosts[0], "h0.example");
        // The first ones are kept, in their order.
        assert_eq!(s.video.subtitle_languages, codes[..MAX_SUBTITLE_LANGUAGES]);
    }

    #[test]
    fn the_default_video_hosts_are_valid() {
        for host in DEFAULT_VIDEO_HOSTS {
            assert!(check_video_host(host).is_ok(), "{host}");
        }
    }
}
