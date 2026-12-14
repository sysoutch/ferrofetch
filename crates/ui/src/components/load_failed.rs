//! Shown in place of the lists when the first snapshot could not be loaded: what
//! happened, and a button that tries again.

use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state;

#[component]
pub fn LoadFailed(reason: String) -> impl IntoView {
    view! {
        <div class="empty-state" role="alert">
            <span class="empty-icon empty-icon-error">
                <Icon name=IconName::Error/>
            </span>
            <h2 class="empty-title">{move || t(Key::LoadFailedTitle)}</h2>
            <p class="empty-hint">{move || t(Key::LoadFailedHint)}</p>
            // The shell's own words, as it gave them.
            <p class="modal-subject load-failed-reason">{reason}</p>
            <button type="button" class="button button-primary" on:click=move |_| state::retry_load()>
                {move || t(Key::Retry)}
            </button>
        </div>
    }
}
