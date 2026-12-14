//! Logins: a user name and password per host, for hosts that need an account. The
//! list is the engine's (`Settings::login_hosts`), changed only through `set_login` and
//! `remove_login`, never through the settings store. Passwords go straight to the
//! credential store: a password field here is write-only and emptied once sent.

use std::sync::Arc;

use ferrofetch_shared::LoginHost;
use leptos::prelude::*;

use super::{Page, SecretStoreNote};
use crate::backend;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::form::editable;
use crate::components::icon::{Icon, IconName};
use crate::components::password_input::PasswordInput;
use crate::i18n::{t, Key};
use crate::state::{perform, stores, SettingsPage};

const NEW_HOST_ID: &str = "login-new-host";
const NEW_USER_ID: &str = "login-new-user";
const NEW_PASSWORD_ID: &str = "login-new-password";

#[component]
pub fn LoginsPage() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let logins = Memo::new(move |_| settings.current.with(|s| s.login_hosts.clone()));
    let confirm = RwSignal::new(None::<ConfirmRequest>);

    let host = RwSignal::new(String::new());
    let user = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let ready = move || {
        editable.get() && host.with(|h| !h.trim().is_empty()) && password.with(|p| !p.is_empty())
    };
    let add = move || {
        if !ready() {
            return;
        }
        let (h, u, p) = (
            host.get_untracked().trim().to_string(),
            user.get_untracked().trim().to_string(),
            password.get_untracked(),
        );
        password.set(String::new());
        host.set(String::new());
        user.set(String::new());
        perform(backend::set_login(h, u, p));
    };

    view! {
        <Page page=SettingsPage::Logins note=Some(Key::LoginsNote)>
            <SecretStoreNote/>
            <ul class="card-list">
                <For each=move || logins.get() key=|login| (login.host.clone(), login.username.clone()) let:login>
                    <LoginRow login=login confirm=confirm/>
                </For>
            </ul>
            <Show when=move || logins.with(Vec::is_empty)>
                <p class="field-hint">{move || t(Key::LoginsEmpty)}</p>
            </Show>
            <form
                class="settings-group"
                aria-labelledby="login-add-title"
                on:submit=move |event| {
                    event.prevent_default();
                    add();
                }
            >
                <h3 class="group-title" id="login-add-title">{move || t(Key::AddLogin)}</h3>
                <div class="setting-row">
                    <label class="setting-label" for=NEW_HOST_ID>{move || t(Key::ColHost)}</label>
                    <div class="setting-control">
                        <div class="setting-line">
                            <input
                                id=NEW_HOST_ID
                                class="text-input input-wide"
                                type="text"
                                spellcheck="false"
                                autocomplete="off"
                                placeholder=move || t(Key::LoginHostExample)
                                disabled=move || !editable.get()
                                prop:value=move || host.get()
                                on:input=move |event| host.set(event_target_value(&event))
                            />
                        </div>
                    </div>
                </div>
                <div class="setting-row">
                    <label class="setting-label" for=NEW_USER_ID>{move || t(Key::ProxyUser)}</label>
                    <div class="setting-control">
                        <div class="setting-line">
                            <input
                                id=NEW_USER_ID
                                class="text-input input-short"
                                type="text"
                                spellcheck="false"
                                autocomplete="off"
                                disabled=move || !editable.get()
                                prop:value=move || user.get()
                                on:input=move |event| user.set(event_target_value(&event))
                            />
                        </div>
                    </div>
                </div>
                <div class="setting-row">
                    <label class="setting-label" for=NEW_PASSWORD_ID>{move || t(Key::PromptPasswordLabel)}</label>
                    <div class="setting-control">
                        <div class="setting-line">
                            <PasswordInput id=NEW_PASSWORD_ID value=password/>
                            <button type="submit" class="button button-primary" disabled=move || !ready()>
                                {move || t(Key::AddLogin)}
                            </button>
                        </div>
                    </div>
                </div>
            </form>
            <ConfirmDialog request=confirm/>
        </Page>
    }
}

/// One login: its host and user, Change (a new user name and password) and Remove.
#[component]
fn LoginRow(login: LoginHost, confirm: RwSignal<Option<ConfirmRequest>>) -> impl IntoView {
    let editable = editable();
    let changing = RwSignal::new(false);
    let user = RwSignal::new(login.username.clone());
    let password = RwSignal::new(String::new());
    let host = login.host.clone();
    let slug: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let (user_id, password_id) = (
        format!("login-{slug}-user"),
        format!("login-{slug}-password"),
    );
    let save = {
        let host = host.clone();
        move || {
            let value = password.get_untracked();
            if value.is_empty() {
                return;
            }
            password.set(String::new());
            changing.set(false);
            perform(backend::set_login(
                host.clone(),
                user.get_untracked().trim().to_string(),
                value,
            ));
        }
    };
    let ask_remove = {
        let host = host.clone();
        move |_| {
            let host = host.clone();
            confirm.set(Some(ConfirmRequest {
                title: Key::RemoveLoginTitle,
                text: Key::RemoveLoginText,
                confirm: Key::RemoveLogin,
                counts: Vec::new(),
                option: None,
                deletes: true,
                on_confirm: Arc::new(move |_| perform(backend::remove_login(host.clone()))),
            }));
        }
    };
    let shown_user = login.username.clone();
    view! {
        <li class="card">
            <div class="card-head">
                <span class="card-title">{host.clone()}</span>
                <span class="card-detail">
                    {move || if shown_user.is_empty() { t(Key::ProxyNoUser).to_string() } else { shown_user.clone() }}
                </span>
                <span class="edit-row-gap"></span>
                <button
                    type="button"
                    class="button button-quiet"
                    aria-expanded=move || if changing.get() { "true" } else { "false" }
                    disabled=move || !editable.get()
                    on:click=move |_| changing.update(|c| *c = !*c)
                >
                    <Icon name=IconName::Edit/>
                    {move || t(Key::ChangeLogin)}
                </button>
                <button
                    type="button"
                    class="icon-button"
                    aria-label=move || t(Key::RemoveLogin)
                    title=move || t(Key::RemoveLogin)
                    disabled=move || !editable.get()
                    on:click=ask_remove
                >
                    <Icon name=IconName::Trash/>
                </button>
            </div>
            <Show when=move || changing.get()>
                {
                    let (user_id, password_id, save) = (user_id.clone(), password_id.clone(), save.clone());
                    view! {
                        <form
                            class="card-body"
                            on:submit=move |event| {
                                event.prevent_default();
                                save();
                            }
                        >
                            <div class="setting-row">
                                <label class="setting-label" for=user_id.clone()>{move || t(Key::ProxyUser)}</label>
                                <div class="setting-control">
                                    <div class="setting-line">
                                        <input
                                            id=user_id.clone()
                                            class="text-input input-short"
                                            type="text"
                                            spellcheck="false"
                                            autocomplete="off"
                                            prop:value=move || user.get()
                                            on:input=move |event| user.set(event_target_value(&event))
                                        />
                                    </div>
                                </div>
                            </div>
                            <div class="setting-row">
                                <label class="setting-label" for=password_id.clone()>{move || t(Key::NewPassword)}</label>
                                <div class="setting-control">
                                    <div class="setting-line">
                                        <PasswordInput id=password_id.clone() value=password/>
                                        <button
                                            type="submit"
                                            class="button button-primary"
                                            disabled=move || !editable.get() || password.with(String::is_empty)
                                        >
                                            {move || t(Key::SaveLogin)}
                                        </button>
                                    </div>
                                    <p class="field-hint">{move || t(Key::LoginPasswordHint)}</p>
                                </div>
                            </div>
                        </form>
                    }
                }
            </Show>
        </li>
    }
}
