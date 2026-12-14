//! Shown in place of the lists when the first snapshot could not be loaded: what
//! happened, and a button that tries again.

use leptos::prelude::*;

use crate::backend::NO_ENGINE;
use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state;

#[component]
pub fn LoadFailed(reason: String) -> impl IntoView {
    // The page's own reason (no shell to talk to) is shown in the user's language; any
    // other reason is the shell's and is shown as given.
    let no_engine = reason == NO_ENGINE;
    let reason = move || match no_engine {
        true => t(Key::LoadFailedNoEngine).to_string(),
        false => reason.clone(),
    };
    view! {
        <div class="empty-state" role="alert">
            <span class="empty-icon empty-icon-error">
                <Icon name=IconName::Error/>
            </span>
            <h2 class="empty-title">{move || t(Key::LoadFailedTitle)}</h2>
            // The general hint (try again, restart) is for an engine that did not
            // answer; with no engine to reach, the reason below says what to do.
            <Show when=move || !no_engine>
                <p class="empty-hint">{move || t(Key::LoadFailedHint)}</p>
            </Show>
            <p class="modal-subject load-failed-reason">{reason}</p>
            <button type="button" class="button button-primary" on:click=move |_| state::retry_load()>
                {move || t(Key::Retry)}
            </button>
        </div>
    }
}
