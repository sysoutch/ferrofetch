//! Shows the engine's open questions one at a time and sends the answer. The engine
//! closes a question with `PromptClosed`; only then does the next one appear. What each
//! question looks like lives in `prompt_bodies`.

use ferrofetch_shared::PromptAnswer;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::modal::Modal;
use crate::components::prompt_bodies::PromptBody;
use crate::i18n::{t, Key};
use crate::state::{notices, stores};

/// Id of the heading every prompt body renders; names the dialog.
pub const PROMPT_TITLE_ID: &str = "prompt-title";

#[component]
pub fn PromptHost() -> impl IntoView {
    let open_prompts = stores().prompts.open;
    let current = Memo::new(move |_| open_prompts.with(|p| p.first().cloned()));
    let waiting = move || open_prompts.with(|p| p.len().saturating_sub(1));
    // Set while an answer is on its way, so a double click cannot answer twice.
    let busy = RwSignal::new(false);
    Effect::new(move |_| {
        current.track();
        busy.set(false);
    });

    let answer = Callback::new(move |answer: PromptAnswer| {
        let Some(prompt) = current.get_untracked() else {
            return;
        };
        busy.set(true);
        spawn_local(async move {
            match backend::answer_prompt(prompt.id, answer).await {
                // Accepted: close it here at once. The engine's `PromptClosed` that
                // usually follows is then a no-op, and if the engine no longer knew the
                // question (it sends nothing then) the window is not left locked.
                Ok(()) => stores().prompts.close(prompt.id),
                Err(error) => {
                    busy.set(false);
                    notices::action_failed(error);
                }
            }
        });
    });
    // Escape is the Cancel answer, and like the buttons it waits while one is sent.
    let cancel = Callback::new(move |_| {
        if !busy.get_untracked() {
            answer.run(PromptAnswer::Cancel);
        }
    });

    view! {
        <Modal
            open=Signal::derive(move || current.with(Option::is_some))
            on_cancel=cancel
            labelled_by=PROMPT_TITLE_ID
            class="prompt"
        >
            {move || {
                current
                    .get()
                    .map(|prompt| {
                        view! { <PromptBody prompt=prompt on_answer=answer busy=busy.into()/> }
                    })
            }}
            <Show when=move || { waiting() > 0 }>
                <p class="prompt-queue">
                    <span>{move || t(Key::PromptMoreWaiting)}</span>
                    <span class="count-badge">{waiting}</span>
                </p>
            </Show>
        </Modal>
    }
}
