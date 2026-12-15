//! The Settings tab: a list of pages at the side and the chosen page beside it. The
//! list works like vertical tabs: Tab reaches the current page's entry, the arrow keys
//! (and Home, End) move between pages. The page shown is remembered while the app runs
//! (`Prefs::settings_page`). Only the page scrolls; the list stays.

mod about;
mod all;
mod appearance;
mod connections;
mod extraction;
mod filters;
mod general;
mod grabber;
mod logins;
mod packagizer;
mod rules;
mod tray;
mod video;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::i18n::{t, Key};
use crate::state::{stores, SettingsPage};

const PAGE_ID: &str = "settings-page";

fn page_title(page: SettingsPage) -> Key {
    match page {
        SettingsPage::General => Key::PageGeneral,
        SettingsPage::Connections => Key::PageConnections,
        SettingsPage::Grabber => Key::TabGrabber,
        SettingsPage::Packagizer => Key::PagePackagizer,
        SettingsPage::Filters => Key::PageFilters,
        SettingsPage::Extraction => Key::PageExtraction,
        SettingsPage::Video => Key::PageVideo,
        SettingsPage::Logins => Key::PageLogins,
        SettingsPage::Appearance => Key::SettingsAppearance,
        SettingsPage::Tray => Key::PageTray,
        SettingsPage::All => Key::PageAll,
        SettingsPage::About => Key::PageAbout,
    }
}

fn entry_id(page: SettingsPage) -> String {
    let index = SettingsPage::ALL
        .iter()
        .position(|p| *p == page)
        .unwrap_or_default();
    format!("settings-entry-{index}")
}

/// The page the arrow key `key` leads to from `page`, if any.
fn page_after_key(page: SettingsPage, key: &str) -> Option<SettingsPage> {
    let pages = SettingsPage::ALL;
    let index = pages.iter().position(|p| *p == page)?;
    let last = pages.len() - 1;
    let next = match key {
        "ArrowDown" => (index + 1).min(last),
        "ArrowUp" => index.saturating_sub(1),
        "Home" => 0,
        "End" => last,
        _ => return None,
    };
    Some(pages[next])
}

#[component]
pub fn SettingsView() -> impl IntoView {
    let current = stores().prefs.settings_page;
    let on_keydown = move |event: web_sys::KeyboardEvent| {
        let Some(next) = page_after_key(current.get_untracked(), &event.key()) else {
            return;
        };
        event.prevent_default();
        current.set(next);
        // Focus follows the selection, as in a tab list.
        let entry = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(&entry_id(next)))
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(entry) = entry {
            let _ = entry.focus();
        }
    };
    let entries = SettingsPage::ALL
        .into_iter()
        .map(|page| {
            let selected = move || current.get() == page;
            view! {
                <button
                    type="button"
                    role="tab"
                    class="settings-entry"
                    id=entry_id(page)
                    aria-selected=move || if selected() { "true" } else { "false" }
                    aria-controls=PAGE_ID
                    tabindex=move || if selected() { "0" } else { "-1" }
                    on:click=move |_| current.set(page)
                >
                    {move || t(page_title(page))}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="settings">
            <nav class="settings-nav" aria-label=move || t(Key::SettingsPagesLabel)>
                <div
                    class="settings-entries"
                    role="tablist"
                    aria-orientation="vertical"
                    on:keydown=on_keydown
                >
                    {entries}
                </div>
            </nav>
            <div
                class="settings-content"
                id=PAGE_ID
                role="tabpanel"
                aria-labelledby=move || entry_id(current.get())
            >
                {move || match current.get() {
                    SettingsPage::General => view! { <general::GeneralPage/> }.into_any(),
                    SettingsPage::Connections => view! { <connections::ConnectionsPage/> }.into_any(),
                    SettingsPage::Grabber => view! { <grabber::GrabberPage/> }.into_any(),
                    SettingsPage::Packagizer => view! { <packagizer::PackagizerPage/> }.into_any(),
                    SettingsPage::Filters => view! { <filters::FiltersPage/> }.into_any(),
                    SettingsPage::Extraction => view! { <extraction::ExtractionPage/> }.into_any(),
                    SettingsPage::Video => view! { <video::VideoPage/> }.into_any(),
                    SettingsPage::Logins => view! { <logins::LoginsPage/> }.into_any(),
                    SettingsPage::Appearance => view! { <appearance::AppearancePage/> }.into_any(),
                    SettingsPage::Tray => view! { <tray::TrayPage/> }.into_any(),
                    SettingsPage::All => view! { <all::AllPage/> }.into_any(),
                    SettingsPage::About => view! { <about::AboutPage/> }.into_any(),
                }}
            </div>
        </div>
    }
}

/// A page's frame: its heading and an optional one-line note under it.
#[component]
fn Page(
    page: SettingsPage,
    #[prop(default = None)] note: Option<Key>,
    children: Children,
) -> impl IntoView {
    let note = note.map(|key| view! { <p class="page-note">{move || t(key)}</p> });
    view! {
        <section class="settings-page" aria-labelledby="settings-page-title">
            <h2 id="settings-page-title" class="section-title">{move || t(page_title(page))}</h2>
            {note}
            {children()}
        </section>
    }
}

/// Shown on the pages that save passwords while the system's password store cannot be
/// reached: nothing typed there can be kept, and saved passwords are not used.
#[component]
fn SecretStoreNote() -> impl IntoView {
    let available = stores().secret_store_available;
    view! {
        <Show when=move || !available.get()>
            <p class="row-warning" role="status">{move || t(Key::SecretStoreUnavailable)}</p>
        </Show>
    }
}
