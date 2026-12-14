//! Which dialog body each kind of question shows (`dialogs/file_exists.rs`,
//! `dialogs/password.rs`, `dialogs/plugin_question.rs`); the host stays the same.

use ferrofetch_shared::{PromptAnswer, PromptKind, UserPrompt};
use leptos::prelude::*;

use crate::components::dialogs::file_exists::FileExistsBody;
use crate::components::dialogs::password::PasswordBody;
use crate::components::dialogs::plugin_question::PluginQuestionBody;

#[component]
pub fn PromptBody(
    prompt: UserPrompt,
    /// For a password question: the last answer gave a password for the same archive.
    did_not_fit: bool,
    on_answer: Callback<(PromptAnswer, bool)>,
    busy: Signal<bool>,
) -> impl IntoView {
    match prompt.kind {
        PromptKind::FileExists { path } => {
            view! { <FileExistsBody path=path on_answer=on_answer busy=busy/> }.into_any()
        }
        PromptKind::ArchivePassword { archive } => view! {
            <PasswordBody archive=archive did_not_fit=did_not_fit on_answer=on_answer busy=busy/>
        }
        .into_any(),
        PromptKind::Plugin { text } => {
            view! { <PluginQuestionBody question=text on_answer=on_answer busy=busy/> }.into_any()
        }
    }
}
