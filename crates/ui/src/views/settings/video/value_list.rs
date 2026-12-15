//! A list of short texts the video page keeps (hosts, subtitle languages): one row per
//! entry with its remove button, and an add bar that reads the typed text with the
//! page's own rule and says under the field why it was not added. Every edit names its
//! entry by value (`ferrofetch_shared::view::list_edit`), so it stays right when it is
//! applied again on the engine's newer settings.

use ferrofetch_shared::view::list_edit::{add_value, remove_value};
use ferrofetch_shared::{SettingProblem, Settings};
use leptos::prelude::*;

use crate::components::form::{editable, problem_text};
use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::stores;

/// The words of one list.
#[derive(Clone, Copy)]
pub struct ListTexts {
    pub title: Key,
    pub note: Key,
    pub empty: Key,
    pub new_label: Key,
    pub placeholder: Key,
    pub add: Key,
    pub remove: Key,
    pub already: Key,
}

/// Why the typed text was not added.
#[derive(Clone, Debug, PartialEq)]
enum AddProblem {
    Refused(SettingProblem),
    AlreadyListed,
}

#[component]
pub fn ValueList(
    /// Prefix of the element ids (unique on the page).
    id: &'static str,
    texts: ListTexts,
    read: fn(&Settings) -> &Vec<String>,
    write: fn(&mut Settings) -> &mut Vec<String>,
    /// The entry the typed text gives, or why it gives none.
    parse: fn(&str) -> Result<String, SettingProblem>,
) -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let entries = Memo::new(move |_| settings.current.with(|s| read(s).clone()));
    let typed = RwSignal::new(String::new());
    let problem = RwSignal::new(None::<AddProblem>);
    let (title_id, input_id, error_id) = (
        format!("{id}-title"),
        format!("{id}-new"),
        format!("{id}-error"),
    );
    let add = move || {
        let value = match parse(&typed.get_untracked()) {
            Ok(value) => value,
            Err(refused) => {
                problem.set(Some(AddProblem::Refused(refused)));
                return;
            }
        };
        if entries.with_untracked(|list| list.contains(&value)) {
            problem.set(Some(AddProblem::AlreadyListed));
            return;
        }
        problem.set(None);
        settings.change(move |s| add_value(write(s), &value));
        typed.set(String::new());
    };
    let error_text = move || {
        problem.get().map(|p| match p {
            AddProblem::Refused(refused) => problem_text(&refused),
            AddProblem::AlreadyListed => t(texts.already).to_string(),
        })
    };
    let labelled_by = title_id.clone();
    let label_for = input_id.clone();
    let error_for = error_id.clone();
    let described = {
        let error_id = error_id.clone();
        move || problem.with(Option::is_some).then(|| error_id.clone())
    };
    view! {
        <section class="settings-group" aria-labelledby=labelled_by>
            <h3 class="group-title" id=title_id>{move || t(texts.title)}</h3>
            <p class="page-note">{move || t(texts.note)}</p>
            <ul class="edit-list">
                <For each=move || entries.get() key=String::clone let:entry>
                    {
                        let removed = entry.clone();
                        view! {
                            <li class="edit-row">
                                <span class="list-value">{entry}</span>
                                <span class="edit-row-gap"></span>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=move || t(texts.remove)
                                    title=move || t(texts.remove)
                                    disabled=move || !editable.get()
                                    on:click=move |_| {
                                        let value = removed.clone();
                                        settings.change(move |s| remove_value(write(s), &value));
                                    }
                                >
                                    <Icon name=IconName::Trash/>
                                </button>
                            </li>
                        }
                    }
                </For>
            </ul>
            <Show when=move || entries.with(Vec::is_empty)>
                <p class="field-hint">{move || t(texts.empty)}</p>
            </Show>
            <form
                class="add-bar"
                on:submit=move |event| {
                    event.prevent_default();
                    add();
                }
            >
                <label class="setting-label" for=label_for>{move || t(texts.new_label)}</label>
                <input
                    id=input_id
                    class="text-input input-short"
                    type="text"
                    spellcheck="false"
                    autocomplete="off"
                    placeholder=move || t(texts.placeholder)
                    disabled=move || !editable.get()
                    aria-invalid=move || if problem.with(Option::is_some) { "true" } else { "false" }
                    aria-describedby=described
                    prop:value=move || typed.get()
                    on:input=move |event| {
                        typed.set(event_target_value(&event));
                        problem.set(None);
                    }
                />
                <button
                    type="submit"
                    class="button"
                    disabled=move || !editable.get() || typed.with(|t| t.trim().is_empty())
                >
                    {move || t(texts.add)}
                </button>
                <Show when=move || problem.with(Option::is_some)>
                    <span class="field-error" id=error_for.clone() role="alert">{error_text}</span>
                </Show>
            </form>
        </section>
    }
}
