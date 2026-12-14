//! Problems the engine met while opening (`Snapshot.warnings`), above the lists until
//! the user dismisses them.

use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::stores;

#[component]
pub fn WarningsBanner() -> impl IntoView {
    let warnings = stores().notices.startup_warnings;
    // The slot is always there, so the window's grid rows stay put without a banner.
    view! {
        <div class="banner-slot">
        <Show when=move || warnings.with(|w| !w.is_empty())>
            <div class="banner" role="status">
                <span class="banner-icon">
                    <Icon name=IconName::Warning/>
                </span>
                <div class="banner-body">
                    <p class="banner-title">{move || t(Key::StartupWarningsTitle)}</p>
                    <ul class="banner-lines">
                        {move || {
                            warnings
                                .get()
                                .into_iter()
                                .map(|line| view! { <li>{line}</li> })
                                .collect_view()
                        }}
                    </ul>
                </div>
                <button
                    type="button"
                    class="icon-button"
                    aria-label=move || t(Key::Dismiss)
                    title=move || t(Key::Dismiss)
                    on:click=move |_| stores().notices.dismiss_startup_warnings()
                >
                    <Icon name=IconName::Close/>
                </button>
            </div>
        </Show>
        </div>
    }
}
