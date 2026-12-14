//! What an empty area shows: what it is for and the next step.

use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};

#[component]
pub fn EmptyState(
    icon: IconName,
    title: Key,
    hint: Key,
    /// The one action that fills this area, if there is one.
    #[prop(optional)]
    action: Option<(Key, Callback<()>)>,
) -> impl IntoView {
    view! {
        <div class="empty-state">
            <span class="empty-icon">
                <Icon name=icon/>
            </span>
            <h2 class="empty-title">{move || t(title)}</h2>
            <p class="empty-hint">{move || t(hint)}</p>
            {action
                .map(|(label, run)| {
                    view! {
                        <button type="button" class="button button-primary" on:click=move |_| run.run(())>
                            {move || t(label)}
                        </button>
                    }
                })}
        </div>
    }
}
