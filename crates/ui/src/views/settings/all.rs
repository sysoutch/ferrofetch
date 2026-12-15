//! All settings: every single-value setting by its technical key (shown as it is, not
//! translated), with an editor for its kind, a mark when it differs from its default,
//! and a reset per row; "Reset all shown" asks first. Lists (proxies, rules, archive
//! passwords, logins) have their own pages. Every change goes through `set_key`'s
//! checks, as on the other pages.

use std::sync::Arc;

use ferrofetch_shared::view::amounts::parse_whole;
use ferrofetch_shared::{all_keys, choices, key_value, set_key, Settings};
use leptos::prelude::*;
use serde_json::Value;

use super::Page;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::form::choices::choice_label;
use crate::components::form::field::{InputSize, TypedInput};
use crate::components::form::{editable, save_key, value_text, Commit, FieldError};
use crate::i18n::{t, Key};
use crate::state::{stores, SettingsPage};

const SEARCH_ID: &str = "all-settings-search";
/// Settings without a default to compare with or go back to: the download folder's
/// default is empty, but the engine fills in the user's downloads folder and keeps the
/// current one when asked for an empty one. (An empty program path is a real default:
/// "not set".)
const NO_DEFAULT: &[&str] = &["general.download_dir"];

fn has_default(key: &str) -> bool {
    !NO_DEFAULT.contains(&key)
}

/// Every key once, with its default.
fn keys() -> Vec<(String, Value)> {
    all_keys(&Settings::default())
        .into_iter()
        .map(|entry| (entry.key, entry.default))
        .collect()
}

#[component]
pub fn AllPage() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let search = RwSignal::new(String::new());
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let all = StoredValue::new(keys());
    let shown = Memo::new(move |_| {
        let needle = search.get().trim().to_lowercase();
        all.with_value(|keys| {
            keys.iter()
                .filter(|(key, _)| {
                    needle.is_empty()
                        || key.contains(&needle)
                        || settings.current.with(|s| {
                            key_value(s, key)
                                .is_some_and(|v| value_text(&v).to_lowercase().contains(&needle))
                        })
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let reset_shown = move |_| {
        // Without the settings that have no default to go back to (`NO_DEFAULT`).
        let rows: Vec<(String, Value)> = shown
            .get_untracked()
            .into_iter()
            .filter(|(key, _)| has_default(key))
            .collect();
        confirm.set(Some(ConfirmRequest {
            title: Key::ResetAllTitle,
            text: Key::ResetAllText,
            confirm: Key::ResetAll,
            counts: vec![(Key::SettingsCount, rows.len())],
            option: None,
            deletes: false,
            on_confirm: Arc::new(move |_| {
                let rows = rows.clone();
                settings.change(move |s| {
                    for (key, default) in &rows {
                        let _ = set_key(s, key, default.clone());
                    }
                });
            }),
        }));
    };
    view! {
        <Page page=SettingsPage::All note=Some(Key::AllNote)>
            <div class="all-bar">
                <label class="visually-hidden" for=SEARCH_ID>{move || t(Key::AllSearch)}</label>
                <input
                    id=SEARCH_ID
                    class="text-input input-wide"
                    type="search"
                    spellcheck="false"
                    autocomplete="off"
                    placeholder=move || t(Key::AllSearch)
                    prop:value=move || search.get()
                    on:input=move |event| search.set(event_target_value(&event))
                />
                <button
                    type="button"
                    class="button"
                    disabled=move || !editable.get() || shown.with(Vec::is_empty)
                    on:click=reset_shown
                >
                    {move || t(Key::ResetAll)}
                </button>
            </div>
            <table class="all-table">
                <thead>
                    <tr>
                        <th scope="col">{move || t(Key::AllSetting)}</th>
                        <th scope="col">{move || t(Key::AllValue)}</th>
                        <th scope="col"><span class="visually-hidden">{move || t(Key::AllActions)}</span></th>
                    </tr>
                </thead>
                <tbody>
                    <For each=move || shown.get() key=|(key, _)| key.clone() let:entry>
                        <KeyRow key=entry.0 default=entry.1/>
                    </For>
                </tbody>
            </table>
            <Show when=move || shown.with(Vec::is_empty)>
                <p class="field-hint">{move || t(Key::AllNothingFound)}</p>
            </Show>
            <ConfirmDialog request=confirm/>
        </Page>
    }
}

/// The input id of a key's editor.
fn editor_id(key: &str) -> String {
    format!("all-{}", key.replace('.', "-"))
}

#[component]
fn KeyRow(key: String, default: Value) -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let value = {
        let key = key.clone();
        Memo::new(move |_| {
            settings
                .current
                .with(|s| key_value(s, &key).unwrap_or(Value::Null))
        })
    };
    let comparable = has_default(&key);
    let changed = {
        let default = default.clone();
        Memo::new(move |_| comparable && value.with(|v| *v != default))
    };
    let reset = {
        let (key, default) = (key.clone(), default.clone());
        move |_| {
            let _ = save_key(&key, default.clone());
        }
    };
    let id = editor_id(&key);
    view! {
        <tr class:is-changed=move || changed.get()>
            <th scope="row" class="all-key">
                <label for=id.clone()>{key.clone()}</label>
                <span class="changed-mark" class:is-on=move || changed.get()>
                    {move || if changed.get() { t(Key::AllChanged) } else { "" }}
                </span>
            </th>
            <td class="all-value">{editor(key, &default, id, value)}</td>
            <td class="all-actions">
                <button
                    type="button"
                    class="button button-quiet"
                    disabled=move || !editable.get() || !changed.get()
                    on:click=reset
                >
                    {move || t(Key::ResetToDefault)}
                </button>
            </td>
        </tr>
    }
}

/// The editor for `key`, by the kind of its default value.
fn editor(key: String, default: &Value, id: String, value: Memo<Value>) -> AnyView {
    let editable = editable();
    match default {
        Value::Bool(_) => view! {
            <input
                id=id
                type="checkbox"
                class="all-check"
                disabled=move || !editable.get()
                prop:checked=move || value.with(|v| v.as_bool() == Some(true))
                on:change=move |event| {
                    let on = event_target_checked(&event);
                    let _ = save_key(&key, Value::from(on));
                }
            />
        }
        .into_any(),
        Value::Object(_) => {
            let options = choices(&key).unwrap_or_default();
            let chosen = options.clone();
            let saved_key = key.clone();
            view! {
                <select
                    id=id
                    class="select"
                    disabled=move || !editable.get()
                    on:change=move |event| {
                        let index = event_target_value(&event).parse::<usize>().ok();
                        if let Some(choice) = index.and_then(|i| chosen.get(i)) {
                            let _ = save_key(&saved_key, choice.clone());
                        }
                    }
                >
                    {options
                        .into_iter()
                        .enumerate()
                        .map(|(index, option)| {
                            let label = choice_label(&key, &option);
                            let raw = value_text(&option);
                            let selected = option.clone();
                            view! {
                                <option value=index.to_string() prop:selected=move || value.with(|v| *v == selected)>
                                    {move || label.map(|k| t(k).to_string()).unwrap_or_else(|| raw.clone())}
                                </option>
                            }
                        })
                        .collect_view()}
                </select>
            }
            .into_any()
        }
        kind => {
            // Numbers are whole numbers; the speed limit (unset by default) may be empty.
            let numeric = matches!(kind, Value::Number(_) | Value::Null);
            let optional = kind.is_null();
            let commit: Commit = if numeric {
                Arc::new(move |text: &str| {
                    if optional && text.trim().is_empty() {
                        return save_key(&key, Value::Null);
                    }
                    let number = parse_whole(text).ok_or(FieldError::NotANumber)?;
                    save_key(&key, Value::from(number))
                })
            } else {
                Arc::new(move |text: &str| save_key(&key, Value::from(text)))
            };
            let shown = Signal::derive(move || value.with(value_text));
            view! {
                <div class="all-field">
                    <TypedInput
                        id=id
                        value=shown
                        commit=commit
                        size=if numeric { InputSize::Number } else { InputSize::Wide }
                        placeholder=optional.then_some(Key::NoLimit)
                    />
                </div>
            }
            .into_any()
        }
    }
}
