//! Every single-value setting by its dotted key (`general.max_downloads`), for the "All
//! settings" page: list them with their defaults, and change one by key. Lists (proxies,
//! rules, archive passwords) have their own pages; the revision is the engine's
//! bookkeeping and the login list is changed only through the login commands, so none
//! of them is a key here.

use serde_json::Value;

use super::validate::{check_setting, SettingProblem};
use super::{
    Density, ExtractTarget, FileExistsPolicy, Language, OnFinish, Settings, Theme, VideoQuality,
};

/// One setting as the "All settings" page shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingEntry {
    /// Dotted path, such as `general.max_downloads`.
    pub key: String,
    pub value: Value,
    pub default: Value,
}

/// Keys left out with everything under them: the revision (engine bookkeeping), the
/// login list (the login commands own it) and every list (their own pages edit them,
/// the video page the hosts and subtitle languages).
const NOT_SINGLE_VALUES: &[&str] = &[
    "revision",
    "login_hosts",
    "packagizer",
    "filters",
    "connection.proxies",
    "extraction.passwords",
    "video.hosts",
    "video.subtitle_languages",
];

/// A choice is serialised as `{"type": "variant"}`; the setting groups never have a
/// field of that name, so such an object is one value, not a group to go into.
const CHOICE_TAG: &str = "type";

/// Separates a group from its field in a key.
const KEY_SEPARATOR: char = '.';

/// Every single-value setting of `s`, with its default, sorted by key.
pub fn all_keys(s: &Settings) -> Vec<SettingEntry> {
    let defaults = leaves(&Settings::default());
    leaves(s)
        .into_iter()
        .zip(defaults)
        .map(|((key, value), (_, default))| SettingEntry {
            key,
            value,
            default,
        })
        .collect()
}

/// `(key, value)` of every single value, sorted by key (the JSON map is sorted).
fn leaves(s: &Settings) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    // Serialising plain data into a JSON value cannot fail.
    if let Ok(whole) = serde_json::to_value(s) {
        collect("", &whole, &mut out);
    }
    out
}

fn collect(prefix: &str, value: &Value, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) if !map.contains_key(CHOICE_TAG) => {
            for (name, child) in map {
                let key = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}{KEY_SEPARATOR}{name}")
                };
                if !NOT_SINGLE_VALUES.contains(&key.as_str()) {
                    collect(&key, child, out);
                }
            }
        }
        leaf => out.push((prefix.to_string(), leaf.clone())),
    }
}

/// The value of `key` in `s`, or `None` when no single-value setting has that key.
pub fn key_value(s: &Settings, key: &str) -> Option<Value> {
    leaves(s)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// The default value of `key`, or `None` when no setting has that key.
pub(super) fn default_of(key: &str) -> Option<Value> {
    leaves(&Settings::default())
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn values_of<T: serde::Serialize>(all: &[T]) -> Vec<Value> {
    all.iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect()
}

/// The values a choice setting can take, in the order to offer them; `None` for a key
/// that is not a choice.
pub fn choices(key: &str) -> Option<Vec<Value>> {
    Some(match key {
        "general.file_exists" => values_of(&FileExistsPolicy::ALL),
        "general.on_finish" => values_of(&OnFinish::ALL),
        "extraction.target" => values_of(&ExtractTarget::ALL),
        "appearance.theme" => values_of(&Theme::ALL),
        "appearance.language" => values_of(&Language::ALL),
        "appearance.density" => values_of(&Density::ALL),
        "video.quality" => values_of(&VideoQuality::ALL),
        _ => return None,
    })
}

/// Sets `key` to `value` when the key exists, the value is of its kind and in range;
/// otherwise `s` is left as it was and the answer says why, in a sentence.
pub fn set_key(s: &mut Settings, key: &str, value: Value) -> Result<(), String> {
    check_setting(key, &value).map_err(|problem| problem.to_string())?;
    let mut whole = serde_json::to_value(&*s).map_err(|_| SettingProblem::WrongType.to_string())?;
    let pointer = format!("/{}", key.replace(KEY_SEPARATOR, "/"));
    let slot = whole
        .pointer_mut(&pointer)
        .ok_or_else(|| SettingProblem::UnknownKey.to_string())?;
    *slot = value;
    // The last word on the kind is serde's: what does not read back is not stored.
    let changed: Settings =
        serde_json::from_value(whole).map_err(|_| SettingProblem::WrongType.to_string())?;
    *s = changed;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::MAX_DOWNLOADS_BOUNDS;

    /// The single-value settings: general 10 (download_dir, max_downloads,
    /// max_per_host, max_chunks, speed_limit_bps, speed_limit_enabled, file_exists,
    /// autostart_on_launch, max_retries, on_finish), connection 3 (two timeouts, user
    /// agent), grabber 4, extraction 4 (enabled, target, overwrite, delete_archives),
    /// appearance 3, tray 3, video 9 (enabled, tool_path, ffmpeg_path, quality and the
    /// five `parts.*`).
    const SCALAR_FIELDS: usize = 10 + 3 + 4 + 4 + 3 + 3 + 9;

    #[test]
    fn all_keys_covers_every_scalar_field() {
        let entries = all_keys(&Settings::default());
        assert_eq!(entries.len(), SCALAR_FIELDS);
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert!(keys.contains(&"general.max_downloads"));
        assert!(keys.contains(&"tray.close_to_tray"));
        assert!(keys.contains(&"general.speed_limit_bps"));
        assert!(keys.contains(&"appearance.theme"));
        assert!(keys.contains(&"video.parts.audio"));
        assert!(!keys.iter().any(|k| k.starts_with("video.hosts")));
        assert!(!keys.iter().any(|k| k.starts_with("video.subtitle_languages")));
        for left_out in [
            "revision",
            "login_hosts",
            "packagizer",
            "filters",
            "connection.proxies",
            "extraction.passwords",
            "video.hosts",
            "video.subtitle_languages",
        ] {
            assert!(
                !keys.iter().any(|k| k.starts_with(left_out)),
                "{left_out} is not a single value"
            );
        }
        assert!(entries.iter().all(|e| e.value == e.default));
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted);
    }

    #[test]
    fn all_keys_shows_the_current_value_beside_the_default() {
        let mut s = Settings::default();
        s.general.max_downloads = 7;
        let entry = all_keys(&s)
            .into_iter()
            .find(|e| e.key == "general.max_downloads")
            .unwrap();
        assert_eq!(entry.value, json!(7));
        assert_eq!(entry.default, json!(3));
    }

    #[test]
    fn key_value_reads_one_setting() {
        let mut s = Settings::default();
        s.grabber.check_parallel = 9;
        assert_eq!(key_value(&s, "grabber.check_parallel"), Some(json!(9)));
        assert_eq!(key_value(&s, "general.speed_limit_bps"), Some(json!(null)));
        assert_eq!(
            key_value(&s, "connection.proxies"),
            None,
            "a list is not a key"
        );
        assert_eq!(key_value(&s, "general"), None);
    }

    #[test]
    fn set_key_round_trips() {
        let mut custom = Settings::default();
        custom.general.max_downloads = 9;
        custom.general.speed_limit_bps = Some(4096);
        custom.general.download_dir = "D:\\dl".into();
        custom.appearance.theme = Theme::Dark;
        custom.tray.close_to_tray = true;
        custom.connection.user_agent = "Mozilla/5.0".into();
        let mut rebuilt = Settings::default();
        for entry in all_keys(&custom) {
            set_key(&mut rebuilt, &entry.key, entry.value.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", entry.key));
        }
        assert_eq!(rebuilt, custom);
        set_key(&mut rebuilt, "general.speed_limit_bps", json!(null)).unwrap();
        assert_eq!(rebuilt.general.speed_limit_bps, None);
    }

    #[test]
    fn set_key_rejects_wrong_type() {
        let mut s = Settings::default();
        for (key, value) in [
            ("general.max_downloads", json!("4")),
            ("general.max_downloads", json!(-1)),
            ("general.max_downloads", json!(2.5)),
            ("general.max_downloads", json!(null)),
            ("tray.close_to_tray", json!("yes")),
            ("appearance.theme", json!({"type": "purple"})),
            ("appearance.theme", json!("dark")),
            ("connection.user_agent", json!(5)),
        ] {
            let refused = set_key(&mut s, key, value.clone());
            assert!(refused.is_err(), "{key} = {value}");
        }
        assert_eq!(s, Settings::default(), "nothing changed");
    }

    #[test]
    fn set_key_rejects_unknown_keys_lists_and_bookkeeping() {
        let mut s = Settings::default();
        for key in [
            "general.nothing",
            "revision",
            "login_hosts",
            "packagizer",
            "filters",
            "connection.proxies",
            "extraction.passwords",
            "general",
            "",
        ] {
            assert!(set_key(&mut s, key, json!(1)).is_err(), "{key}");
            assert!(set_key(&mut s, key, json!([])).is_err(), "{key}");
        }
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn set_key_rejects_out_of_range_values_with_a_reason() {
        let mut s = Settings::default();
        let reason = set_key(&mut s, "general.max_downloads", json!(0)).unwrap_err();
        assert!(
            reason.contains(&MAX_DOWNLOADS_BOUNDS.min.to_string()),
            "{reason}"
        );
        assert!(set_key(&mut s, "general.download_dir", json!("relative")).is_err());
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn every_choice_setting_lists_its_values() {
        for entry in all_keys(&Settings::default()) {
            match (&entry.default, choices(&entry.key)) {
                (Value::Object(_), Some(values)) => {
                    assert!(values.contains(&entry.default), "{}", entry.key);
                    assert!(values.len() >= 2, "{}", entry.key);
                }
                (Value::Object(_), None) => panic!("{} has no choices", entry.key),
                (_, Some(_)) => panic!("{} is not a choice", entry.key),
                (_, None) => {}
            }
        }
    }
}
