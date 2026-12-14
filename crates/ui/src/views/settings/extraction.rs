//! Extraction: whether and where finished packages are unpacked, and the archive
//! passwords tried on every archive, in order. The engine adds a password it learns
//! to that list, so every list edit here names its password by value
//! (`ferrofetch_shared::view::list_edit`) and stays right when it is applied again on
//! the engine's newer list. A password is shown masked until its row's button shows it.

use ferrofetch_shared::view::list_edit::{add_value, place_value, remove_value};
use leptos::prelude::*;

use super::Page;
use crate::components::form::choices::extract_target_options;
use crate::components::form::editable;
use crate::components::form::field::{Choice, Toggle};
use crate::components::form::reorder::{DragHandle, DragState, MoveButtons};
use crate::components::form::{flag_setter, key_flag};
use crate::components::icon::{Icon, IconName};
use crate::components::password_input::PasswordInput;
use crate::i18n::{t, Key};
use crate::state::{stores, SettingsPage};

const LIST_ID: &str = "archive-passwords";
const NEW_PASSWORD_ID: &str = "archive-password-new";
/// What a hidden password shows: always the same, so not even its length shows.
const MASK: &str = "••••••••";

#[component]
pub fn ExtractionPage() -> impl IntoView {
    let settings = stores().settings;
    let target = Signal::derive(move || settings.current.with(|s| s.extraction.target));
    view! {
        <Page page=SettingsPage::Extraction>
            <Toggle
                id="extract-enabled"
                label=Key::SettingExtractAuto
                checked=key_flag(|s| s.extraction.enabled)
                set=flag_setter(|s, on| s.extraction.enabled = on)
            />
            <Choice
                name="extract-target"
                legend=Key::SettingExtractTarget
                options=extract_target_options()
                current=target
                choose=Callback::new(move |value| settings.change(move |s| s.extraction.target = value))
            />
            <Toggle
                id="extract-overwrite"
                label=Key::SettingExtractOverwrite
                checked=key_flag(|s| s.extraction.overwrite)
                set=flag_setter(|s, on| s.extraction.overwrite = on)
            />
            <Toggle
                id="extract-delete"
                label=Key::SettingExtractDelete
                hint=Some(Key::SettingExtractDeleteHint)
                checked=key_flag(|s| s.extraction.delete_archives)
                set=flag_setter(|s, on| s.extraction.delete_archives = on)
            />
            <PasswordList/>
        </Page>
    }
}

#[component]
fn PasswordList() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let passwords = Memo::new(move |_| settings.current.with(|s| s.extraction.passwords.clone()));
    let len = Signal::derive(move || passwords.with(Vec::len));
    let move_to = Callback::new(move |(from, to): (usize, usize)| {
        let Some(value) = passwords.with_untracked(|list| list.get(from).cloned()) else {
            return;
        };
        settings.change(move |s| place_value(&mut s.extraction.passwords, &value, to));
    });
    let drag = DragState::new(LIST_ID, move_to);
    let new_password = RwSignal::new(String::new());
    let already = RwSignal::new(false);
    let add = move || {
        let value = new_password.get_untracked();
        if value.is_empty() {
            return;
        }
        if passwords.with_untracked(|list| list.contains(&value)) {
            already.set(true);
            return;
        }
        already.set(false);
        settings.change(move |s| add_value(&mut s.extraction.passwords, &value));
        new_password.set(String::new());
    };
    // A row is rebuilt when its place changes (its buttons act on its index), so a
    // password shown is hidden again once moved.
    let rows = move || passwords.get().into_iter().enumerate().collect::<Vec<_>>();
    view! {
        <section class="settings-group" aria-labelledby="passwords-title">
            <h3 class="group-title" id="passwords-title">{move || t(Key::ArchivePasswords)}</h3>
            <p class="page-note">{move || t(Key::ArchivePasswordsNote)}</p>
            <ul class="edit-list" id=LIST_ID>
                <For each=rows key=|(index, value)| (*index, value.clone()) let:entry>
                    {
                        let (index, value) = entry;
                        let shown = RwSignal::new(false);
                        let removed = value.clone();
                        let label = move || {
                            if shown.get() { t(Key::PropHidePassword) } else { t(Key::PropShowPassword) }
                        };
                        view! {
                            <li
                                class="edit-row"
                                class:is-moving=move || drag.is_moving(index)
                                data-row=index.to_string()
                                data-drop=move || drag.marker(index)
                            >
                                <DragHandle index=index drag=drag/>
                                <span class="password-text" class:is-masked=move || !shown.get()>
                                    {move || if shown.get() { value.clone() } else { MASK.to_string() }}
                                </span>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-pressed=move || if shown.get() { "true" } else { "false" }
                                    aria-label=label
                                    title=label
                                    on:click=move |_| shown.update(|s| *s = !*s)
                                >
                                    <Icon name=IconName::Eye/>
                                </button>
                                <span class="edit-row-gap"></span>
                                <MoveButtons index=index len=len on_move=move_to/>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=move || t(Key::RemovePassword)
                                    title=move || t(Key::RemovePassword)
                                    disabled=move || !editable.get()
                                    on:click=move |_| {
                                        let value = removed.clone();
                                        settings.change(move |s| remove_value(&mut s.extraction.passwords, &value));
                                    }
                                >
                                    <Icon name=IconName::Trash/>
                                </button>
                            </li>
                        }
                    }
                </For>
            </ul>
            <Show when=move || passwords.with(Vec::is_empty)>
                <p class="field-hint">{move || t(Key::ArchivePasswordsEmpty)}</p>
            </Show>
            <form
                class="add-bar"
                on:submit=move |event| {
                    event.prevent_default();
                    add();
                }
            >
                <label class="setting-label" for=NEW_PASSWORD_ID>{move || t(Key::NewPassword)}</label>
                <PasswordInput id=NEW_PASSWORD_ID value=new_password/>
                <button
                    type="submit"
                    class="button"
                    disabled=move || !editable.get() || new_password.with(String::is_empty)
                >
                    {move || t(Key::AddPassword)}
                </button>
            </form>
            <Show when=move || already.get()>
                <p class="field-error" role="alert">{move || t(Key::PasswordAlreadyListed)}</p>
            </Show>
        </section>
    }
}
