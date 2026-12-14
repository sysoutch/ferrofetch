//! The window: toolbar, tabs, the active tab's panel, status bar, and the layers above
//! them (prompts, the add-links dialog, toasts).

use leptos::prelude::*;

use crate::components::add_links_dialog::AddLinksDialog;
use crate::components::prompt_host::PromptHost;
use crate::components::status_bar::StatusBar;
use crate::components::tab_bar::{panel_id, tab_id, TabBar};
use crate::components::toast_host::ToastHost;
use crate::components::toolbar::Toolbar;
use crate::components::warnings_banner::WarningsBanner;
use crate::i18n::{self, t, Key};
use crate::state::{self, appearance, Tab};
use crate::views::downloads::DownloadsView;
use crate::views::grabber::GrabberView;
use crate::views::settings::SettingsView;

#[component]
pub fn App() -> impl IntoView {
    let stores = state::init();
    i18n::init(
        stores
            .settings
            .current
            .with_untracked(|s| s.appearance.language),
    );
    appearance::install(stores.settings);
    state::connect();

    let tab = stores.prefs.tab;
    let loaded = stores.loaded;
    view! {
        <div class="app">
            <Toolbar/>
            <TabBar/>
            <WarningsBanner/>
            <main
                class="panel"
                role="tabpanel"
                id=move || panel_id(tab.get())
                aria-labelledby=move || tab_id(tab.get())
            >
                <Show
                    when=move || loaded.get()
                    fallback=|| view! { <p class="loading">{move || t(Key::Loading)}</p> }
                >
                    {move || match tab.get() {
                        Tab::Downloads => view! { <DownloadsView/> }.into_any(),
                        Tab::Grabber => view! { <GrabberView/> }.into_any(),
                        Tab::Settings => view! { <SettingsView/> }.into_any(),
                    }}
                </Show>
            </main>
            <StatusBar/>
        </div>
        <PromptHost/>
        <AddLinksDialog/>
        <ToastHost/>
    }
}
