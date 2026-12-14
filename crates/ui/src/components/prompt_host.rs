//! Shows the engine's open questions one at a time and sends the answer. The engine
//! closes a question with `PromptClosed`; only then does the next one appear. What each
//! question looks like lives in `prompt_bodies` and `dialogs/`.
//!
//! A file-exists question the session has an answer for (see `view::prompt_memory`) is
//! answered at once without showing; the first time that happens a notice says so and
//! offers to ask each time again.

use ferrofetch_shared::{PromptAnswer, PromptKind, UserPrompt};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::modal::Modal;
use crate::components::prompt_bodies::PromptBody;
use crate::i18n::{t, Key};
use crate::state::notices::{ToastAction, ToastKind};
use crate::state::{notices, stores};

/// Id of the heading every prompt body renders; names the dialog.
pub const PROMPT_TITLE_ID: &str = "prompt-title";

/// The words of a file-exists answer, for the notice that says it was used.
fn answer_label(answer: &PromptAnswer) -> Key {
    match answer {
        PromptAnswer::Overwrite => Key::Overwrite,
        PromptAnswer::Skip => Key::Skip,
        PromptAnswer::Rename => Key::Rename,
        _ => Key::Cancel,
    }
}

#[component]
pub fn PromptHost() -> impl IntoView {
    let prompts = stores().prompts;
    let open_prompts = prompts.open;
    let memory = prompts.memory;
    let current = Memo::new(move |_| open_prompts.with(|p| p.first().cloned()));
    // The question shown: the current one, unless the session answers it by itself.
    let shown = Memo::new(move |_| {
        current
            .get()
            .filter(|p| memory.with(|m| m.automatic(p).is_none()))
    });
    let waiting = move || open_prompts.with(|p| p.len().saturating_sub(1));
    // Set while an answer is on its way, so a double click cannot answer twice.
    let busy = RwSignal::new(false);
    Effect::new(move |_| {
        current.track();
        busy.set(false);
    });

    // Sends `answer` to `prompt`. Accepted: the question closes here at once (the
    // engine's `PromptClosed` that usually follows is then a no-op, and if the engine
    // no longer knew the question the window is not left locked), and the user's own
    // answers are remembered for the session's rules.
    let send = move |prompt: UserPrompt, answer: PromptAnswer, for_session: bool, by_hand: bool| {
        busy.set(true);
        spawn_local(async move {
            match backend::answer_prompt(prompt.id, answer.clone()).await {
                Ok(()) => {
                    if by_hand {
                        memory.update(|m| m.answered(&prompt, &answer, for_session));
                    }
                    stores().prompts.close(prompt.id);
                }
                Err(error) => {
                    busy.set(false);
                    // A session answer that cannot be sent is not tried again: the
                    // question is shown instead.
                    if !by_hand {
                        memory.update(|m| m.forget_file_exists());
                    }
                    notices::action_failed(error);
                }
            }
        });
    };

    // The session's answer, sent once per question as soon as it is first.
    let answered_by_session = StoredValue::new(None::<u64>);
    Effect::new(move |_| {
        let Some(prompt) = current.get() else { return };
        let Some(answer) = memory.with(|m| m.automatic(&prompt)) else {
            return;
        };
        if answered_by_session.get_value() == Some(prompt.id) {
            return;
        }
        answered_by_session.set_value(Some(prompt.id));
        let first = memory.try_update(|m| m.applied_silently()).unwrap_or(false);
        if first {
            let path = match &prompt.kind {
                PromptKind::FileExists { path } => path.clone(),
                _ => String::new(),
            };
            stores().notices.push_with_action(
                ToastKind::Success,
                Key::NoticeSessionAnswerUsed,
                vec![t(answer_label(&answer)).to_string(), path],
                true,
                Some(ToastAction::AskFileExistsAgain),
            );
        }
        send(prompt, answer, false, false);
    });

    let answer = Callback::new(move |(answer, for_session): (PromptAnswer, bool)| {
        let Some(prompt) = shown.get_untracked() else {
            return;
        };
        send(prompt, answer, for_session, true);
    });
    // Escape is the Cancel answer, and like the buttons it waits while one is sent.
    let cancel = Callback::new(move |_| {
        if !busy.get_untracked() {
            answer.run((PromptAnswer::Cancel, false));
        }
    });

    view! {
        <Modal
            open=Signal::derive(move || shown.with(Option::is_some))
            on_cancel=cancel
            labelled_by=PROMPT_TITLE_ID
            class="prompt"
        >
            {move || {
                shown
                    .get()
                    .map(|prompt| {
                        let did_not_fit = memory
                            .with_untracked(|m| m.password_did_not_fit(&prompt));
                        view! {
                            <PromptBody
                                prompt=prompt
                                did_not_fit=did_not_fit
                                on_answer=answer
                                busy=busy.into()
                            />
                        }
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
