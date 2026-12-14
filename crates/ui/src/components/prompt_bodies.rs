//! What each kind of question shows and which answers it offers. Plain stand-ins:
//! a later task gives them their final content; the host stays as it is.

use ferrofetch_shared::{PromptAnswer, PromptKind, UserPrompt};
use leptos::prelude::*;

use crate::components::prompt_host::PROMPT_TITLE_ID;
use crate::i18n::{t, Key};

#[component]
pub fn PromptBody(
    prompt: UserPrompt,
    on_answer: Callback<PromptAnswer>,
    busy: Signal<bool>,
) -> impl IntoView {
    match prompt.kind {
        PromptKind::FileExists { path } => {
            view! { <FileExistsBody path=path on_answer=on_answer busy=busy/> }.into_any()
        }
        PromptKind::ArchivePassword { archive } => view! {
            <TextAnswerBody
                title=Key::PromptPasswordTitle
                body=Some(Key::PromptPasswordBody)
                subject=archive
                label=Key::PromptPasswordLabel
                wrap=PromptAnswer::Password
                on_answer=on_answer
                busy=busy
            />
        }
        .into_any(),
        PromptKind::Plugin { text } => view! {
            <TextAnswerBody
                title=Key::PromptPluginTitle
                body=None
                subject=text
                label=Key::PromptPluginLabel
                wrap=PromptAnswer::Text
                on_answer=on_answer
                busy=busy
            />
        }
        .into_any(),
    }
}

#[component]
fn FileExistsBody(
    path: String,
    on_answer: Callback<PromptAnswer>,
    busy: Signal<bool>,
) -> impl IntoView {
    let button = move |label: Key, answer: PromptAnswer, class: &'static str| {
        view! {
            <button
                type="button"
                class=format!("button {class}")
                disabled=move || busy.get()
                on:click=move |_| on_answer.run(answer.clone())
            >
                {move || t(label)}
            </button>
        }
    };
    view! {
        <h2 id=PROMPT_TITLE_ID class="modal-title">{move || t(Key::PromptFileExistsTitle)}</h2>
        <p class="modal-text">{move || t(Key::PromptFileExistsBody)}</p>
        <p class="modal-subject">{path}</p>
        <div class="modal-actions">
            {button(Key::Cancel, PromptAnswer::Cancel, "button-quiet")}
            <span class="modal-actions-gap"></span>
            {button(Key::Skip, PromptAnswer::Skip, "")}
            {button(Key::Rename, PromptAnswer::Rename, "")}
            {button(Key::Overwrite, PromptAnswer::Overwrite, "button-primary")}
        </div>
    }
}

#[component]
fn TextAnswerBody(
    title: Key,
    body: Option<Key>,
    /// The archive name or the plugin's question, shown as given.
    subject: String,
    label: Key,
    /// Turns the typed text into the answer kind this question expects.
    wrap: fn(String) -> PromptAnswer,
    on_answer: Callback<PromptAnswer>,
    busy: Signal<bool>,
) -> impl IntoView {
    const INPUT_ID: &str = "prompt-answer";
    let text = RwSignal::new(String::new());
    let input = NodeRef::<leptos::html::Input>::new();
    // The dialog stays open from one question to the next, so the browser does not
    // move focus by itself: put it in the field, ready to type.
    Effect::new(move |_| {
        if let Some(element) = input.get() {
            let _ = element.focus();
        }
    });
    view! {
        <form on:submit=move |event| {
            event.prevent_default();
            on_answer.run(wrap(text.get_untracked()));
        }>
            <h2 id=PROMPT_TITLE_ID class="modal-title">{move || t(title)}</h2>
            {body.map(|key| view! { <p class="modal-text">{move || t(key)}</p> })}
            <p class="modal-subject">{subject}</p>
            <label class="field-label" for=INPUT_ID>{move || t(label)}</label>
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
                    on:click=move |_| on_answer.run(PromptAnswer::Cancel)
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
