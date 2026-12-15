//! The words for every choice setting's values, for the pages that offer them and for
//! the "All settings" page, which finds them by key and value.

use ferrofetch_shared::{
    Density, ExtractTarget, FileExistsPolicy, Language, OnFinish, Theme, VideoQuality,
};
use serde_json::Value;

use crate::i18n::Key;

pub fn file_exists_options() -> Vec<(FileExistsPolicy, Key)> {
    FileExistsPolicy::ALL
        .into_iter()
        .map(|p| {
            let key = match p {
                FileExistsPolicy::Ask => Key::AskEachTime,
                FileExistsPolicy::Overwrite => Key::Overwrite,
                FileExistsPolicy::Skip => Key::Skip,
                FileExistsPolicy::Rename => Key::Rename,
            };
            (p, key)
        })
        .collect()
}

pub fn on_finish_options() -> Vec<(OnFinish, Key)> {
    OnFinish::ALL
        .into_iter()
        .map(|o| {
            let key = match o {
                OnFinish::Nothing => Key::OnFinishNothing,
                OnFinish::Quit => Key::OnFinishQuit,
                OnFinish::Sleep => Key::OnFinishSleep,
                OnFinish::Shutdown => Key::OnFinishShutdown,
            };
            (o, key)
        })
        .collect()
}

pub fn extract_target_options() -> Vec<(ExtractTarget, Key)> {
    ExtractTarget::ALL
        .into_iter()
        .map(|target| {
            let key = match target {
                ExtractTarget::SameFolder => Key::ExtractSameFolder,
                ExtractTarget::SubfolderPerArchive => Key::ExtractSubfolder,
            };
            (target, key)
        })
        .collect()
}

pub fn theme_options() -> Vec<(Theme, Key)> {
    vec![
        (Theme::System, Key::ThemeSystem),
        (Theme::Light, Key::ThemeLight),
        (Theme::Dark, Key::ThemeDark),
    ]
}

pub fn language_options() -> Vec<(Language, Key)> {
    vec![
        (Language::En, Key::LanguageEnglish),
        (Language::De, Key::LanguageGerman),
    ]
}

pub fn density_options() -> Vec<(Density, Key)> {
    vec![
        (Density::Comfortable, Key::DensityComfortable),
        (Density::Compact, Key::DensityCompact),
    ]
}

pub fn video_quality_options() -> Vec<(VideoQuality, Key)> {
    VideoQuality::ALL
        .into_iter()
        .map(|quality| {
            let key = match quality {
                VideoQuality::Best => Key::QualityBest,
                VideoQuality::UpTo1080 => Key::QualityUpTo1080,
                VideoQuality::UpTo720 => Key::QualityUpTo720,
            };
            (quality, key)
        })
        .collect()
}

/// The words for `value` of the choice setting `key`, if it is one.
pub fn choice_label(key: &str, value: &Value) -> Option<Key> {
    fn find<T: serde::Serialize>(options: Vec<(T, Key)>, value: &Value) -> Option<Key> {
        options
            .into_iter()
            .find(|(option, _)| serde_json::to_value(option).ok().as_ref() == Some(value))
            .map(|(_, label)| label)
    }
    match key {
        "general.file_exists" => find(file_exists_options(), value),
        "general.on_finish" => find(on_finish_options(), value),
        "extraction.target" => find(extract_target_options(), value),
        "appearance.theme" => find(theme_options(), value),
        "appearance.language" => find(language_options(), value),
        "appearance.density" => find(density_options(), value),
        "video.quality" => find(video_quality_options(), value),
        _ => None,
    }
}
