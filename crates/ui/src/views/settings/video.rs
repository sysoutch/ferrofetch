//! Video sites: whether pages of the listed hosts go to yt-dlp, where yt-dlp and ffmpeg
//! are, the hosts, the quality, which parts of a video are fetched and in which
//! subtitle languages. yt-dlp is a program of its own that the user installs (or lets
//! Ferrofetch download from its official release); nothing runs it unless the switch
//! is on.

mod tools;
mod value_list;

use ferrofetch_shared::view::video_page::{host_from_input, language_from_input};
use leptos::prelude::*;

use super::Page;
use crate::components::form::choices::video_quality_options;
use crate::components::form::field::{Choice, Toggle};
use crate::components::form::{flag_setter, key_flag};
use crate::i18n::{t, Key};
use crate::state::{stores, SettingsPage};
use tools::ToolGroups;
use value_list::{ListTexts, ValueList};

const HOST_TEXTS: ListTexts = ListTexts {
    title: Key::VideoHosts,
    note: Key::VideoHostsNote,
    empty: Key::VideoHostsEmpty,
    new_label: Key::NewHost,
    placeholder: Key::VideoHostExample,
    add: Key::AddHost,
    remove: Key::RemoveHost,
    already: Key::HostAlreadyListed,
};

const LANGUAGE_TEXTS: ListTexts = ListTexts {
    title: Key::SubtitleLanguages,
    note: Key::SubtitleLanguagesNote,
    empty: Key::SubtitleLanguagesEmpty,
    new_label: Key::NewLanguage,
    placeholder: Key::LanguageCodeExample,
    add: Key::AddLanguage,
    remove: Key::RemoveLanguage,
    already: Key::LanguageAlreadyListed,
};

#[component]
pub fn VideoPage() -> impl IntoView {
    let settings = stores().settings;
    let quality = Signal::derive(move || settings.current.with(|s| s.video.quality));
    view! {
        <Page page=SettingsPage::Video note=Some(Key::VideoNotice)>
            <Toggle
                id="video-enabled"
                label=Key::SettingVideoEnabled
                checked=key_flag(|s| s.video.enabled)
                set=flag_setter(|s, on| s.video.enabled = on)
            />
            <ToolGroups/>
            <ValueList
                id="video-hosts"
                texts=HOST_TEXTS
                read=|s| &s.video.hosts
                write=|s| &mut s.video.hosts
                parse=host_from_input
            />
            <section class="settings-group" aria-labelledby="video-quality-title">
                <h3 class="group-title" id="video-quality-title">{move || t(Key::VideoQuality)}</h3>
                <Choice
                    name="video-quality"
                    legend=Key::VideoQualityLimit
                    options=video_quality_options()
                    current=quality
                    choose=Callback::new(move |value| settings.change(move |s| s.video.quality = value))
                />
                <p class="page-note">{move || t(Key::VideoSpeedNote)}</p>
                <p class="page-note">{move || t(Key::VideoProxyNote)}</p>
            </section>
            <section class="settings-group" aria-labelledby="video-fetch-title">
                <h3 class="group-title" id="video-fetch-title">{move || t(Key::VideoParts)}</h3>
                <Parts/>
            </section>
            <ValueList
                id="video-languages"
                texts=LANGUAGE_TEXTS
                read=|s| &s.video.subtitle_languages
                write=|s| &mut s.video.subtitle_languages
                parse=language_from_input
            />
        </Page>
    }
}

/// One switch per part of a video page; each chosen part becomes its own link.
#[component]
fn Parts() -> impl IntoView {
    view! {
        <Toggle
            id="video-part-video"
            label=Key::PartVideo
            checked=key_flag(|s| s.video.parts.video)
            set=flag_setter(|s, on| s.video.parts.video = on)
        />
        <Toggle
            id="video-part-audio"
            label=Key::PartAudio
            checked=key_flag(|s| s.video.parts.audio)
            set=flag_setter(|s, on| s.video.parts.audio = on)
        />
        <Toggle
            id="video-part-subtitles"
            label=Key::PartSubtitles
            checked=key_flag(|s| s.video.parts.subtitles)
            set=flag_setter(|s, on| s.video.parts.subtitles = on)
        />
        <Toggle
            id="video-part-thumbnail"
            label=Key::PartThumbnail
            checked=key_flag(|s| s.video.parts.thumbnail)
            set=flag_setter(|s, on| s.video.parts.thumbnail = on)
        />
        <Toggle
            id="video-part-description"
            label=Key::PartDescription
            checked=key_flag(|s| s.video.parts.description)
            set=flag_setter(|s, on| s.video.parts.description = on)
        />
    }
}
