//! The engine's "the file already exists" question: the path, the four answers, and
//! "use this answer for the rest of this session". With that ticked, Overwrite, Skip
//! or Rename answers every later file-exists question until the window closes (the
//! prompt host does that, see `view::prompt_memory`); Cancel is never kept. Focus
//! starts on Cancel, the answer that changes no file.

use ferrofetch_shared::PromptAnswer;
use leptos::html;
use leptos::prelude::*;

use crate::components::prompt_host::PROMPT_TITLE_ID;
use crate::i18n::{t, Key};

const REMEMBER_ID: &str = "prompt-remember";

#[component]
pub fn FileExistsBody(
    path: String,
    /// The answer, and whether it is for the rest of the session.
    on_answer: Callback<(PromptAnswer, bool)>,
    busy: Signal<bool>,
) -> impl IntoView {
    let remember = RwSignal::new(false);
    let cancel = NodeRef::<html::Button>::new();
    // The dialog stays open from one question to the next, so the browser does not
    // move focus by itself.
    Effect::new(move |_| {
        if let Some(button) = cancel.get() {
            let _ = button.focus();
        }
    });
    let answer = move |answer: PromptAnswer| on_answer.run((answer, remember.get_untracked()));
    let button = move |label: Key, reply: PromptAnswer, class: &'static str| {
        view! {
            <button
                type="button"
                class=format!("button {class}")
                disabled=move || busy.get()
                on:click=move |_| answer(reply.clone())
            >
                {move || t(label)}
            </button>
        }
    };
    view! {
        <h2 id=PROMPT_TITLE_ID class="modal-title">{move || t(Key::PromptFileExistsTitle)}</h2>
        <p class="modal-text">{move || t(Key::PromptFileExistsBody)}</p>
        <p class="modal-subject">{path}</p>
        <label class="check-field prompt-remember" for=REMEMBER_ID>
            <input
                id=REMEMBER_ID
                type="checkbox"
                prop:checked=move || remember.get()
                on:change=move |event| remember.set(event_target_checked(&event))
            />
            <span>{move || t(Key::PromptRememberAnswer)}</span>
        </label>
        <div class="modal-actions">
            <button
                node_ref=cancel
                type="button"
                class="button button-quiet"
                disabled=move || busy.get()
                on:click=move |_| on_answer.run((PromptAnswer::Cancel, false))
            >
                {move || t(Key::Cancel)}
            </button>
            <span class="modal-actions-gap"></span>
            {button(Key::Skip, PromptAnswer::Skip, "")}
            {button(Key::Rename, PromptAnswer::Rename, "")}
            {button(Key::Overwrite, PromptAnswer::Overwrite, "button-primary")}
        </div>
    }
}
