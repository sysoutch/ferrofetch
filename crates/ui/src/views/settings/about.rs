//! About: which version this is, where it keeps its data, and under which licences it
//! comes, with UnRAR's restriction said in plain words and the place the full notices
//! are installed. Nothing here can be changed.

use leptos::prelude::*;

use super::Page;
use crate::i18n::{t, Key};
use crate::state::{stores, SettingsPage};

/// The files the installer puts in the notices folder (`crates/app/tauri.conf.json`).
const NOTICE_FILES: &str = "THIRD-PARTY.md, LICENSE-MIT, LICENSE-APACHE";

/// One labelled, read-only line.
#[component]
fn Fact(label: Key, value: Signal<String>) -> impl IntoView {
    view! {
        <div class="setting-row">
            <span class="setting-label">{move || t(label)}</span>
            <div class="setting-control">
                <span class="about-value">{move || value.get()}</span>
            </div>
        </div>
    }
}

#[component]
pub fn AboutPage() -> impl IntoView {
    let info = stores().app_info;
    // Empty until the shell has answered (a moment after start).
    let fact = move |read: fn(&ferrofetch_shared::AppInfo) -> &String| {
        Signal::derive(move || info.with(|i| i.as_ref().map(|i| read(i).clone()).unwrap_or_default()))
    };
    view! {
        <Page page=SettingsPage::About>
            <Fact label=Key::AboutVersion value=fact(|i| &i.version)/>
            <Fact label=Key::AboutDataFolder value=fact(|i| &i.data_dir)/>
            <section class="settings-group" aria-labelledby="about-licence-title">
                <h3 class="group-title" id="about-licence-title">{move || t(Key::AboutLicenceTitle)}</h3>
                <p class="about-text">{move || t(Key::AboutLicenceOwn)}</p>
                <p class="about-text">{move || t(Key::AboutLicenceUnrar)}</p>
                <p class="about-text">{move || t(Key::AboutLicenceOthers)}</p>
                <Fact label=Key::AboutNoticesFolder value=fact(|i| &i.notices_dir)/>
                <p class="field-hint">{NOTICE_FILES}</p>
            </section>
        </Page>
    }
}
