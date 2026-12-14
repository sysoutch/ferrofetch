//! The window: toolbar, tabs, the active tab's panel, status bar, and the layers above
//! them (prompts, the add-links dialog, the when-finished countdown, toasts).

use leptos::prelude::*;

use crate::components::dialogs::add_links::AddLinksDialog;
use crate::components::dialogs::countdown::CountdownDialog;
use crate::components::link_intake::LinkIntake;
use crate::components::load_failed::LoadFailed;
use crate::components::prompt_host::PromptHost;
use crate::components::status_bar::StatusBar;
use crate::components::tab_bar::{panel_id, tab_id, TabBar};
use crate::components::toast_host::ToastHost;
use crate::components::toolbar::Toolbar;
use crate::components::warnings_banner::WarningsBanner;
use crate::i18n::{self, t, Key};
use crate::state::{self, appearance, LoadState, Tab};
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
    // A memo, so a resync that keeps the state Ready does not rebuild the panel.
    let load = Memo::new(move |_| stores.load.get());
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
                {move || match load.get() {
                    LoadState::Loading => {
                        view! { <p class="loading">{move || t(Key::Loading)}</p> }.into_any()
                    }
                    LoadState::Failed(reason) => view! { <LoadFailed reason=reason/> }.into_any(),
                    LoadState::Ready => match tab.get() {
                        Tab::Downloads => view! { <DownloadsView/> }.into_any(),
                        Tab::Grabber => view! { <GrabberView/> }.into_any(),
                        Tab::Settings => view! { <SettingsView/> }.into_any(),
                    },
                }}
            </main>
            <StatusBar/>
        </div>
        <PromptHost/>
        <AddLinksDialog/>
        <LinkIntake/>
        // Opens when the shell starts counting, so it lands above any dialog open then.
        <CountdownDialog/>
        <ToastHost/>
    }
}
