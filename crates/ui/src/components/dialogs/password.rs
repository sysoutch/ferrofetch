//! The engine's archive-password question: the archive's name, a password field with a
//! show button, OK and Cancel. When it asks again for the archive the last answer gave
//! a password for, a line says that password did not fit. The password goes only to
//! the engine: it is never logged, kept or shown in a notice.

use ferrofetch_shared::PromptAnswer;
use leptos::html;
use leptos::prelude::*;

use crate::components::password_input::PasswordInput;
use crate::components::prompt_host::PROMPT_TITLE_ID;
use crate::i18n::{t, Key};

const INPUT_ID: &str = "prompt-password";

#[component]
pub fn PasswordBody(
    archive: String,
    /// The last answer gave a password for this same archive.
    did_not_fit: bool,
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
    let wrong = did_not_fit.then(|| {
        view! { <p class="prompt-wrong" role="alert">{move || t(Key::PromptPasswordWrong)}</p> }
    });
    view! {
        <form on:submit=move |event| {
            event.prevent_default();
            let typed = text.get_untracked();
            if !typed.is_empty() {
                on_answer.run((PromptAnswer::Password(typed), false));
            }
        }>
            <h2 id=PROMPT_TITLE_ID class="modal-title">{move || t(Key::PromptPasswordTitle)}</h2>
            <p class="modal-text">{move || t(Key::PromptPasswordBody)}</p>
            <p class="modal-subject">{archive}</p>
            {wrong}
            <label class="field-label" for=INPUT_ID>{move || t(Key::PromptPasswordLabel)}</label>
            <PasswordInput id=INPUT_ID value=text node=input/>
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
                <button
                    type="submit"
                    class="button button-primary"
                    disabled=move || busy.get() || text.with(String::is_empty)
                >
                    {move || t(Key::Ok)}
                </button>
            </div>
        </form>
    }
}
