//! Connections: the proxy list, the timeouts and the user agent.
//!
//! Proxies are tried in order: the first enabled one is used, the next only when it
//! cannot be reached. A proxy's password lives in the credential store under its
//! address (host and port) and never in the settings; this page can only replace or
//! remove it (`set_proxy_password`), never read it. When a proxy's address is edited,
//! the stored password stays with the old address, and the row says so.

use std::collections::HashSet;
use std::sync::Arc;

use ferrofetch_shared::view::amounts::parse_whole;
use ferrofetch_shared::view::list_edit::move_item;
use ferrofetch_shared::{
    check_proxy_host, check_proxy_port, default_user_agent, ProxyEntry, ProxyKind,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use super::Page;
use crate::backend;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::form::field::{InputSize, Row, Select, TypedField};
use crate::components::form::reorder::{DragHandle, DragState, MoveButtons};
use crate::components::form::{
    editable, key_text, number_commit, save_key, text_commit, Commit, FieldError,
};
use crate::components::icon::{Icon, IconName};
use crate::components::password_input::PasswordInput;
use crate::i18n::{t, Key};
use crate::state::{notices, stores, SettingsPage};

const LIST_ID: &str = "proxy-list";
/// The port a new proxy entry starts with: the usual one of HTTP proxies.
const DEFAULT_PROXY_PORT: u16 = 8080;
const USER_AGENT_KEY: &str = "connection.user_agent";

#[component]
pub fn ConnectionsPage() -> impl IntoView {
    let editable = editable();
    let user_agent = key_text(USER_AGENT_KEY);
    let is_default = move || user_agent.get() == default_user_agent();
    view! {
        <Page page=SettingsPage::Connections>
            <ProxyList/>
            <section class="settings-group" aria-labelledby="timeouts-title">
                <h3 class="group-title" id="timeouts-title">{move || t(Key::Timeouts)}</h3>
                <TypedField
                    id="conn-connect-timeout"
                    label=Key::SettingConnectTimeout
                    value=key_text("connection.connect_timeout_secs")
                    commit=number_commit("connection.connect_timeout_secs")
                    size=InputSize::Number
                >
                    <span class="setting-aside">{move || t(Key::Seconds)}</span>
                </TypedField>
                <TypedField
                    id="conn-read-timeout"
                    label=Key::SettingReadTimeout
                    value=key_text("connection.read_timeout_secs")
                    commit=number_commit("connection.read_timeout_secs")
                    size=InputSize::Number
                    hint=Some(Key::SettingReadTimeoutHint)
                >
                    <span class="setting-aside">{move || t(Key::Seconds)}</span>
                </TypedField>
            </section>
            <section class="settings-group" aria-labelledby="agent-title">
                <h3 class="group-title" id="agent-title">{move || t(Key::UserAgentTitle)}</h3>
                <TypedField
                    id="conn-user-agent"
                    label=Key::SettingUserAgent
                    value=user_agent
                    commit=text_commit(USER_AGENT_KEY)
                    hint=Some(Key::SettingUserAgentHint)
                >
                    <button
                        type="button"
                        class="button"
                        disabled=move || !editable.get() || is_default()
                        on:click=move |_| {
                            if let Err(problem) = save_key(USER_AGENT_KEY, Value::from(default_user_agent())) {
                                notices::action_failed(problem.text());
                            }
                        }
                    >
                        {move || t(Key::ResetToDefault)}
                    </button>
                </TypedField>
            </section>
        </Page>
    }
}

#[component]
fn ProxyList() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let proxies = Memo::new(move |_| settings.current.with(|s| s.connection.proxies.clone()));
    let len = Signal::derive(move || proxies.with(Vec::len));
    // Rows whose address was edited here: their stored password belongs to the old one.
    let moved_address = RwSignal::new(HashSet::<usize>::new());
    // Only this page edits the proxy list, so a list edit may set the whole list.
    let set_list =
        move |list: Vec<ProxyEntry>| settings.change(move |s| s.connection.proxies = list.clone());
    let move_to = Callback::new(move |(from, to): (usize, usize)| {
        let mut list = proxies.get_untracked();
        move_item(&mut list, from, to);
        // The notes follow rows by place; after a move they would point at the wrong one.
        moved_address.set(HashSet::new());
        set_list(list);
    });
    let drag = DragState::new(LIST_ID, move_to);
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let add = move |_| {
        let mut list = proxies.get_untracked();
        list.push(ProxyEntry {
            enabled: true,
            kind: ProxyKind::Http,
            host: String::new(),
            port: DEFAULT_PROXY_PORT,
            username: None,
        });
        set_list(list);
    };
    view! {
        <section class="settings-group" aria-labelledby="proxies-title">
            <h3 class="group-title" id="proxies-title">{move || t(Key::Proxies)}</h3>
            <p class="page-note">{move || t(Key::ProxiesNote)}</p>
            <ul class="card-list" id=LIST_ID>
                <For each=move || 0..len.get() key=|index| *index let:index>
                    <ProxyRow
                        index=index
                        proxies=proxies
                        len=len
                        drag=drag
                        move_to=move_to
                        moved_address=moved_address
                        confirm=confirm
                    />
                </For>
            </ul>
            <Show when=move || proxies.with(Vec::is_empty)>
                <p class="field-hint">{move || t(Key::ProxiesEmpty)}</p>
            </Show>
            <div class="add-bar">
                <button type="button" class="button" disabled=move || !editable.get() on:click=add>
                    <Icon name=IconName::Add/>
                    {move || t(Key::AddProxy)}
                </button>
            </div>
            <ConfirmDialog request=confirm/>
        </section>
    }
}

fn kind_options() -> Vec<(ProxyKind, Key)> {
    vec![
        (ProxyKind::Http, Key::ProxyHttp),
        (ProxyKind::Socks5, Key::ProxySocks5),
    ]
}

#[component]
fn ProxyRow(
    index: usize,
    proxies: Memo<Vec<ProxyEntry>>,
    len: Signal<usize>,
    drag: DragState,
    move_to: Callback<(usize, usize)>,
    moved_address: RwSignal<HashSet<usize>>,
    confirm: RwSignal<Option<ConfirmRequest>>,
) -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let entry =
        Memo::new(move |_| proxies.with(|list| list.get(index).cloned().unwrap_or_default()));
    // Index-based: the row's own entry, as long as the list keeps its place.
    let edit = move |change: fn(&mut ProxyEntry, &str), text: String| {
        settings.change(move |s| {
            if let Some(proxy) = s.connection.proxies.get_mut(index) {
                change(proxy, &text);
            }
        });
    };
    let id = move |field: &str| format!("proxy-{index}-{field}");

    let host_commit: Commit = Arc::new(move |text: &str| {
        check_proxy_host(text).map_err(FieldError::Problem)?;
        let host = text.trim().to_string();
        // A first host is no change of address: nothing can be stored for an empty one.
        if entry.with_untracked(|e| !e.host.trim().is_empty() && e.host != host) {
            moved_address.update(|rows| {
                rows.insert(index);
            });
        }
        edit(|p, text| p.host = text.to_string(), host);
        Ok(())
    });
    let port_commit: Commit = Arc::new(move |text: &str| {
        let number = parse_whole(text).ok_or(FieldError::NotANumber)?;
        check_proxy_port(number).map_err(FieldError::Problem)?;
        if entry.with_untracked(|e| !e.host.trim().is_empty() && u64::from(e.port) != number) {
            moved_address.update(|rows| {
                rows.insert(index);
            });
        }
        edit(
            |p, text| p.port = text.parse().unwrap_or(p.port),
            number.to_string(),
        );
        Ok(())
    });
    let user_commit: Commit = Arc::new(move |text: &str| {
        edit(
            |p, text| p.username = (!text.trim().is_empty()).then(|| text.trim().to_string()),
            text.to_string(),
        );
        Ok(())
    });
    let set_kind = Callback::new(move |kind: ProxyKind| {
        settings.change(move |s| {
            if let Some(proxy) = s.connection.proxies.get_mut(index) {
                proxy.kind = kind;
            }
        })
    });
    let set_enabled = move |on: bool| {
        settings.change(move |s| {
            if let Some(proxy) = s.connection.proxies.get_mut(index) {
                proxy.enabled = on;
            }
        })
    };

    // The password goes from this field to the credential store and nowhere else; the
    // field is emptied as soon as it is sent.
    let password = RwSignal::new(String::new());
    let status = RwSignal::new(None::<Key>);
    let address = move || entry.with(|e| (e.host.trim().to_string(), e.port));
    let store_password = move |value: Option<String>| {
        let (host, port) = address();
        let done = if value.is_some() {
            Key::ProxyPasswordSaved
        } else {
            Key::ProxyPasswordRemoved
        };
        spawn_local(async move {
            match backend::set_proxy_password(host, port, value).await {
                Ok(()) => {
                    status.try_set(Some(done));
                    moved_address.try_update(|rows| {
                        rows.remove(&index);
                    });
                }
                Err(error) => notices::action_failed(error),
            }
        });
    };
    let save_password = move |_| {
        let value = password.get_untracked();
        if value.is_empty() {
            return;
        }
        password.set(String::new());
        store_password(Some(value));
    };
    let forget_password = move |_| store_password(None);

    let ask_remove = move |_| {
        let removed = entry.get_untracked();
        confirm.set(Some(ConfirmRequest {
            title: Key::RemoveProxyTitle,
            text: Key::RemoveProxyText,
            confirm: Key::RemoveProxy,
            counts: Vec::new(),
            option: None,
            deletes: true,
            on_confirm: Arc::new(move |_| {
                let gone = removed.clone();
                // By value: the entry the user saw, wherever it is now.
                settings.change(move |s| {
                    if let Some(at) = s.connection.proxies.iter().position(|p| *p == gone) {
                        s.connection.proxies.remove(at);
                    }
                });
                moved_address.set(HashSet::new());
                // Its stored password goes too, unless another entry has the same address.
                let (host, port) = (removed.host.trim().to_string(), removed.port);
                let shared = proxies.with_untracked(|list| {
                    list.iter()
                        .filter(|p| p.host.trim() == host && p.port == port)
                        .count()
                        > 1
                });
                if !host.is_empty() && !shared {
                    crate::state::perform(backend::set_proxy_password(host, port, None));
                }
            }),
        }));
    };

    let title = move || {
        entry.with(|e| {
            if e.host.trim().is_empty() {
                t(Key::NewProxy).to_string()
            } else {
                format!("{}:{}", e.host.trim(), e.port)
            }
        })
    };
    let has_host = move || entry.with(|e| !e.host.trim().is_empty());
    view! {
        <li
            class="card"
            class:is-moving=move || drag.is_moving(index)
            data-row=index.to_string()
            data-drop=move || drag.marker(index)
        >
            <div class="card-head">
                <DragHandle index=index drag=drag/>
                <label class="check-field" for=id("enabled")>
                    <input
                        id=id("enabled")
                        type="checkbox"
                        disabled=move || !editable.get()
                        prop:checked=move || entry.with(|e| e.enabled)
                        on:change=move |event| set_enabled(event_target_checked(&event))
                    />
                    <span class="card-title">{title}</span>
                </label>
                <span class="edit-row-gap"></span>
                <MoveButtons index=index len=len on_move=move_to/>
                <button
                    type="button"
                    class="icon-button"
                    aria-label=move || t(Key::RemoveProxy)
                    title=move || t(Key::RemoveProxy)
                    disabled=move || !editable.get()
                    on:click=ask_remove
                >
                    <Icon name=IconName::Trash/>
                </button>
            </div>
            <div class="card-body">
                <Row id=id("kind") label=Key::ProxyKind>
                    <Select
                        id=id("kind")
                        options=kind_options()
                        current=Signal::derive(move || entry.with(|e| e.kind))
                        choose=set_kind
                    />
                </Row>
                <TypedField
                    id=id("host")
                    label=Key::ProxyHost
                    value=Signal::derive(move || entry.with(|e| e.host.clone()))
                    commit=host_commit
                    placeholder=Some(Key::ProxyHostExample)
                />
                <TypedField
                    id=id("port")
                    label=Key::ProxyPort
                    value=Signal::derive(move || entry.with(|e| e.port.to_string()))
                    commit=port_commit
                    size=InputSize::Number
                />
                <TypedField
                    id=id("user")
                    label=Key::ProxyUser
                    value=Signal::derive(move || entry.with(|e| e.username.clone().unwrap_or_default()))
                    commit=user_commit
                    size=InputSize::Short
                    placeholder=Some(Key::ProxyNoUser)
                />
                <Row id=id("password") label=Key::PromptPasswordLabel hint=Some(Key::ProxyPasswordHint)>
                    <PasswordInput id=id("password") value=password/>
                    <button
                        type="button"
                        class="button"
                        disabled=move || !editable.get() || !has_host() || password.with(String::is_empty)
                        on:click=save_password
                    >
                        {move || t(Key::SavePassword)}
                    </button>
                    <button
                        type="button"
                        class="button button-quiet"
                        disabled=move || !editable.get() || !has_host()
                        on:click=forget_password
                    >
                        {move || t(Key::RemoveStoredPassword)}
                    </button>
                </Row>
                <Show when=move || moved_address.with(|rows| rows.contains(&index))>
                    <p class="row-warning" role="status">{move || t(Key::ProxyAddressChanged)}</p>
                </Show>
                {move || status.get().map(|key| view! { <p class="row-status" role="status">{move || t(key)}</p> })}
            </div>
        </li>
    }
}
