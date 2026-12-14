//! A password field with a button that shows or hides what was typed. The text lives
//! in the caller's signal and nowhere else: it is never logged or stored.

use leptos::html;
use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};

#[component]
pub fn PasswordInput(
    #[prop(into)] id: String,
    value: RwSignal<String>,
    /// Lets the owner put focus in the field.
    #[prop(optional)]
    node: Option<NodeRef<html::Input>>,
) -> impl IntoView {
    let visible = RwSignal::new(false);
    let label = move || {
        if visible.get() {
            t(Key::PropHidePassword)
        } else {
            t(Key::PropShowPassword)
        }
    };
    let node = node.unwrap_or_default();
    view! {
        <div class="password-input">
            <input
                node_ref=node
                id=id.clone()
                class="text-input"
                type=move || if visible.get() { "text" } else { "password" }
                autocomplete="off"
                spellcheck="false"
                prop:value=move || value.get()
                on:input=move |event| value.set(event_target_value(&event))
            />
            <button
                type="button"
                class="icon-button"
                aria-pressed=move || if visible.get() { "true" } else { "false" }
                aria-label=label
                title=label
                aria-controls=id
                on:click=move |_| visible.update(|v| *v = !*v)
            >
                <Icon name=IconName::Eye/>
            </button>
        </div>
    }
}
