//! A question a host's plugin asks (which mirror, a code from a page): its text as
//! given, a text field, OK and Cancel.

use ferrofetch_shared::PromptAnswer;
use leptos::html;
use leptos::prelude::*;

use crate::components::prompt_host::PROMPT_TITLE_ID;
use crate::i18n::{t, Key};

const INPUT_ID: &str = "prompt-answer";

#[component]
pub fn PluginQuestionBody(
    question: String,
    on_answer: Callback<(PromptAnswer, bool)>,
    busy: Signal<bool>,
) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let input = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(element) = input.get() {
            let _ = element.focus();
        }
    });
    view! {
        <form on:submit=move |event| {
            event.prevent_default();
            on_answer.run((PromptAnswer::Text(text.get_untracked()), false));
        }>
            <h2 id=PROMPT_TITLE_ID class="modal-title">{move || t(Key::PromptPluginTitle)}</h2>
            <p class="modal-subject">{question}</p>
            <label class="field-label" for=INPUT_ID>{move || t(Key::PromptPluginLabel)}</label>
            <input
                node_ref=input
                id=INPUT_ID
                class="text-input"
                type="text"
                autocomplete="off"
                spellcheck="false"
                prop:value=move || text.get()
                on:input=move |event| text.set(event_target_value(&event))
            />
            <div class="modal-actions">
                <span class="modal-actions-gap"></span>
                <button
                    type="button"
                    class="button button-quiet"
                    disabled=move || busy.get()
                    on:click=move |_| on_answer.run((PromptAnswer::Cancel, false))
                >
                    {move || t(Key::Cancel)}
                </button>
                <button type="submit" class="button button-primary" disabled=move || busy.get()>
                    {move || t(Key::Ok)}
                </button>
            </div>
        </form>
    }
}
