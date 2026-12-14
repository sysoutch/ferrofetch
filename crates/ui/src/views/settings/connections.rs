//! Connections: the proxy list, the timeouts and the user agent.
//!
//! Proxies are tried in order: the first enabled one is used, the next only when it
//! cannot be reached. A proxy's password lives in the credential store under its
//! address (host and port) and never in the settings; this page can only replace or
//! remove it (`set_proxy_password`), never read it, and the engine uses it only with a
//! user name, so the field is offered only then.
//!
//! Every entry has an id (`ProxyEntry::id`); rows are keyed by it and every edit finds
//! its entry by id when it is applied (`edit_proxy`), also when it is applied again on
//! newer settings, so what a row holds (a typed password, its notes) never lands on
//! another proxy. Stored passwords that no entry uses after a change are deleted by the
//! engine when it applies the change (`stale_proxy_passwords`); the page only says what
//! will happen (the removal dialog) and what did (a row's note, from the settings the
//! engine confirmed).

use std::collections::HashSet;
use std::sync::Arc;

use ferrofetch_shared::view::amounts::parse_whole;
use ferrofetch_shared::view::list_edit::move_item;
use ferrofetch_shared::view::proxy_secret::{proxy_secret_gate, SecretGate};
use ferrofetch_shared::view::typed_password::{typed_password_after, RowAddress, TypedPassword};
use ferrofetch_shared::{
    check_proxy_host, check_proxy_port, default_user_agent, edit_proxy, proxy_address,
    stale_proxy_passwords, ProxyAddress, ProxyEntry, ProxyKind,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use super::{Page, SecretStoreNote};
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

/// How a row's password status looks: done, waiting, or not done.
fn status_class(key: Key) -> &'static str {
    match key {
        Key::ProxyPasswordSaved | Key::ProxyPasswordRemoved => "row-status",
        Key::ProxyPasswordWaiting => "field-hint",
        _ => "row-warning",
    }
}

/// Moves the entry with `id` to place `to` (by id, so it holds when applied again).
fn move_proxy(list: &mut Vec<ProxyEntry>, id: u64, to: usize) {
    if let Some(from) = list.iter().position(|p| p.id == id) {
        move_item(list, from, to);
    }
}

#[component]
fn ProxyList() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let proxies = Memo::new(move |_| settings.current.with(|s| s.connection.proxies.clone()));
    let ids =
        Memo::new(move |_| proxies.with(|list| list.iter().map(|p| p.id).collect::<Vec<_>>()));
    let len = Signal::derive(move || proxies.with(Vec::len));
    // Rows whose old address lost its stored password: decided from what the engine
    // confirmed, as it deletes them when it applies the change.
    let old_password_removed = RwSignal::new(HashSet::<u64>::new());
    let confirmed = Memo::new(move |_| settings.confirmed.with(|s| s.connection.proxies.clone()));
    Effect::new(move |previous: Option<Vec<ProxyEntry>>| {
        let now = confirmed.get();
        // A row's notes go when its entry leaves the confirmed list.
        old_password_removed.update(|rows| rows.retain(|id| now.iter().any(|p| p.id == *id)));
        if let Some(before) = previous {
            let stale = stale_proxy_passwords(&before, &now);
            for proxy in &now {
                let old = before
                    .iter()
                    .find(|p| p.id == proxy.id)
                    .and_then(|p| proxy_address(&p.host, p.port));
                let new = proxy_address(&proxy.host, proxy.port);
                if old
                    .as_ref()
                    .is_some_and(|old| Some(old) != new.as_ref() && stale.contains(old))
                {
                    old_password_removed.update(|rows| {
                        rows.insert(proxy.id);
                    });
                }
            }
        }
        now
    });
    let move_to = Callback::new(move |(from, to): (usize, usize)| {
        let Some(id) = proxies.with_untracked(|list| list.get(from).map(|p| p.id)) else {
            return;
        };
        settings.change(move |s| move_proxy(&mut s.connection.proxies, id, to));
    });
    let drag = DragState::new(LIST_ID, move_to);
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let add = move |_| {
        // From the store, which remembers the ids of the whole session: an id is never
        // used twice, so a new entry cannot take the place of one whose removal is dropped.
        let id = settings.new_proxy_id();
        // Off until it has a host: an entry without one cannot be used.
        settings.change(move |s| {
            if s.connection.proxies.iter().all(|p| p.id != id) {
                s.connection.proxies.push(ProxyEntry {
                    id,
                    enabled: false,
                    kind: ProxyKind::Http,
                    host: String::new(),
                    port: DEFAULT_PROXY_PORT,
                    username: None,
                });
            }
        });
    };
    view! {
        <section class="settings-group" aria-labelledby="proxies-title">
            <h3 class="group-title" id="proxies-title">{move || t(Key::Proxies)}</h3>
            <p class="page-note">{move || t(Key::ProxiesNote)}</p>
            <SecretStoreNote/>
            <ul class="card-list" id=LIST_ID>
                <For each=move || ids.get() key=|id| *id let:id>
                    <ProxyRow
                        id=id
                        proxies=proxies
                        len=len
                        drag=drag
                        move_to=move_to
                        confirm=confirm
                        old_password_removed=old_password_removed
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
    id: u64,
    proxies: Memo<Vec<ProxyEntry>>,
    len: Signal<usize>,
    drag: DragState,
    move_to: Callback<(usize, usize)>,
    confirm: RwSignal<Option<ConfirmRequest>>,
    old_password_removed: RwSignal<HashSet<u64>>,
) -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let index = Memo::new(move |_| proxies.with(|list| list.iter().position(|p| p.id == id)));
    let place = Signal::derive(move || index.get().unwrap_or_default());
    let entry = Memo::new(move |_| {
        proxies.with(|list| {
            list.iter()
                .find(|p| p.id == id)
                .cloned()
                .unwrap_or_default()
        })
    });
    // Every edit finds the entry by its id when it is applied; a gone entry is left alone.
    let edit = move |change: std::rc::Rc<dyn Fn(&mut ProxyEntry)>| {
        settings.change(move |s| {
            edit_proxy(&mut s.connection.proxies, id, |p| change(p));
        });
    };
    let dom_id = move |field: &str| format!("proxy-{id}-{field}");

    let password = RwSignal::new(String::new());
    let status = RwSignal::new(None::<Key>);
    // A typed password is dropped when the row moves (the list changed under it).
    Effect::new(move |previous: Option<Option<usize>>| {
        let now = index.get();
        if previous.is_some_and(|p| p != now) {
            password.set(String::new());
        }
        now
    });
    // A typed password belongs to one address (`typed_password_after`): the one the row
    // showed when it was typed. Only this row's own host or port commit takes it along,
    // so a host committed by the click on Save itself does not lose it. When the row
    // shows another address for any other reason (a dropped save putting the old one
    // back, a report from the engine), the field is emptied and the row says so: Save
    // must never store a password under an address it was not typed for.
    let shown = Memo::new(move |_| entry.with(|e| proxy_address(&e.host, e.port)));
    // `None`: nothing is typed.
    let typed_for = StoredValue::new(None::<RowAddress>);
    Effect::new(move |_| {
        if password.with(String::is_empty) {
            typed_for.set_value(None);
        } else if typed_for.with_value(Option::is_none) {
            typed_for.set_value(Some(shown.get_untracked()));
            // Typed again: the line asking for it has done its job.
            if status.get_untracked() == Some(Key::ProxyPasswordAddressChanged) {
                status.set(None);
            }
        }
    });
    // Looks at the address the row shows (or is about to show, for its own commit) and
    // moves the typed password along or empties it. The `try_` calls: a field's last
    // commit can run while its page is taken down, after the row's values are gone.
    let follow_address = move |address: &RowAddress, own_commit: bool| {
        let belongs_to = typed_for.try_get_value().flatten();
        match typed_password_after(belongs_to.as_ref(), address, own_commit) {
            TypedPassword::NoneTyped => {}
            TypedPassword::Kept { belongs_to } => {
                typed_for.try_set_value(Some(belongs_to));
            }
            TypedPassword::Emptied => {
                typed_for.try_set_value(None);
                password.try_set(String::new());
                status.try_set(Some(Key::ProxyPasswordAddressChanged));
            }
        }
    };
    Effect::new(move |_| follow_address(&shown.get(), false));
    // For this row's host and port commits, before the edit is made: `after` gives the
    // address the entry will have. A password that no longer belongs to the address
    // shown is emptied first and is not taken along.
    let take_password_along = move |after: &dyn Fn(&ProxyEntry) -> RowAddress| {
        let addresses = entry.try_with_untracked(|e| (proxy_address(&e.host, e.port), after(e)));
        if let Some((now, then)) = addresses {
            follow_address(&now, false);
            follow_address(&then, true);
        }
    };

    let host_commit: Commit = {
        let edit = send_wrapper::SendWrapper::new(edit);
        Arc::new(move |text: &str| {
            check_proxy_host(text).map_err(FieldError::Problem)?;
            let host = text.trim().to_string();
            take_password_along(&|e| proxy_address(&host, e.port));
            edit(std::rc::Rc::new(move |p: &mut ProxyEntry| {
                p.host = host.clone()
            }));
            Ok(())
        })
    };
    let port_commit: Commit = {
        let edit = send_wrapper::SendWrapper::new(edit);
        Arc::new(move |text: &str| {
            let number = parse_whole(text).ok_or(FieldError::NotANumber)?;
            check_proxy_port(number).map_err(FieldError::Problem)?;
            let port = u16::try_from(number).map_err(|_| FieldError::NotANumber)?;
            take_password_along(&|e| proxy_address(&e.host, port));
            edit(std::rc::Rc::new(move |p: &mut ProxyEntry| p.port = port));
            Ok(())
        })
    };
    let user_commit: Commit = {
        let edit = send_wrapper::SendWrapper::new(edit);
        Arc::new(move |text: &str| {
            let user = text.trim().to_string();
            edit(std::rc::Rc::new(move |p: &mut ProxyEntry| {
                p.username = (!user.is_empty()).then(|| user.clone());
            }));
            Ok(())
        })
    };
    let set_kind = Callback::new(move |kind: ProxyKind| {
        edit(std::rc::Rc::new(move |p: &mut ProxyEntry| p.kind = kind))
    });
    let set_enabled =
        move |on: bool| edit(std::rc::Rc::new(move |p: &mut ProxyEntry| p.enabled = on));

    let has_host = move || entry.with(|e| check_proxy_host(&e.host).is_ok());
    let has_user =
        move || entry.with(|e| e.username.as_deref().is_some_and(|u| !u.trim().is_empty()));
    // A password is stored or removed only against settings the engine confirmed
    // (`proxy_secret_gate`): pressing the button records the request with the address
    // shown, the row says it is waiting, and the request goes once nothing is pending
    // and the confirmed list holds this entry at that address; otherwise it is dropped
    // and the row says why. The password lives only in this signal meanwhile. A field
    // committed by the same click (leaving it) is part of what is waited for. Which
    // address a typed password is for is settled before that (`typed_password_after`).
    let request = RwSignal::new(None::<(ProxyAddress, Option<String>)>);
    let confirmed_list =
        Memo::new(move |_| settings.confirmed.with(|s| s.connection.proxies.clone()));
    Effect::new(move |_| {
        let Some((address, value)) = request.get() else {
            return;
        };
        let gate = confirmed_list
            .with(|list| proxy_secret_gate(settings.settled.get(), list, id, &address));
        let storing = value.is_some();
        match gate {
            SecretGate::Wait => {}
            SecretGate::EntryGone | SecretGate::AddressChanged => {
                request.set(None);
                status.set(Some(match (gate, storing) {
                    (SecretGate::EntryGone, true) => Key::ProxyPasswordNotStoredGone,
                    (SecretGate::EntryGone, false) => Key::ProxyPasswordNotRemovedGone,
                    (_, true) => Key::ProxyPasswordNotStoredAddress,
                    (_, false) => Key::ProxyPasswordNotRemovedAddress,
                }));
            }
            SecretGate::Send => {
                request.set(None);
                let done = if storing {
                    Key::ProxyPasswordSaved
                } else {
                    Key::ProxyPasswordRemoved
                };
                spawn_local(async move {
                    match backend::set_proxy_password(address.host, address.port, value).await {
                        Ok(()) => {
                            status.try_set(Some(done));
                            old_password_removed.try_update(|rows| {
                                rows.remove(&id);
                            });
                        }
                        Err(error) => {
                            status.try_set(None);
                            notices::action_failed(error);
                        }
                    }
                });
            }
        }
    });
    let store_password = move |value: Option<String>| {
        let address = entry.with_untracked(|e| proxy_address(&e.host, e.port));
        let Some(address) = address else { return };
        status.set(Some(Key::ProxyPasswordWaiting));
        request.set(Some((address, value)));
    };
    let save_password = move |_| {
        // Once more at the click, so nothing typed for another address is ever recorded.
        follow_address(&shown.get_untracked(), false);
        let value = password.get_untracked();
        if value.is_empty() {
            return;
        }
        password.set(String::new());
        store_password(Some(value));
    };
    let forget_password = move |_| store_password(None);

    // The dialog says what the engine will do when it applies the removal.
    let ask_remove = move |_| {
        let before = proxies.get_untracked();
        let after: Vec<ProxyEntry> = before.iter().filter(|p| p.id != id).cloned().collect();
        let has_address = entry.with_untracked(|e| !e.host.trim().is_empty());
        let text = if !stale_proxy_passwords(&before, &after).is_empty() {
            Key::RemoveProxyText
        } else if has_address {
            Key::RemoveProxyTextShared
        } else {
            Key::RemoveProxyTextPlain
        };
        confirm.set(Some(ConfirmRequest {
            title: Key::RemoveProxyTitle,
            text,
            confirm: Key::RemoveProxy,
            counts: Vec::new(),
            option: None,
            deletes: true,
            on_confirm: Arc::new(move |_| {
                settings.change(move |s| s.connection.proxies.retain(|p| p.id != id));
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
    view! {
        <li
            class="card"
            class:is-moving=move || drag.is_moving(place.get())
            data-row=move || place.get().to_string()
            data-drop=move || drag.marker(place.get())
        >
            <div class="card-head">
                <DragHandle index=place drag=drag/>
                <label class="check-field" for=dom_id("enabled")>
                    <input
                        id=dom_id("enabled")
                        type="checkbox"
                        // Without a host it cannot be switched on; one that is on
                        // (a hand-edited file) can always be switched off.
                        disabled=move || !editable.get() || (!has_host() && !entry.with(|e| e.enabled))
                        aria-describedby=move || (!has_host()).then(|| dom_id("needs-host"))
                        prop:checked=move || entry.with(|e| e.enabled)
                        on:change=move |event| set_enabled(event_target_checked(&event))
                    />
                    <span class="card-title">{title}</span>
                </label>
                <Show when=move || !has_host()>
                    <span class="card-detail" id=dom_id("needs-host")>{move || t(Key::ProxyNeedsHost)}</span>
                </Show>
                <span class="edit-row-gap"></span>
                <MoveButtons index=place len=len on_move=move_to/>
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
                <Row id=dom_id("kind") label=Key::ProxyKind>
                    <Select
                        id=dom_id("kind")
                        options=kind_options()
                        current=Signal::derive(move || entry.with(|e| e.kind))
                        choose=set_kind
                    />
                </Row>
                <TypedField
                    id=dom_id("host")
                    label=Key::ProxyHost
                    value=Signal::derive(move || entry.with(|e| e.host.clone()))
                    commit=host_commit
                    placeholder=Some(Key::ProxyHostExample)
                />
                <TypedField
                    id=dom_id("port")
                    label=Key::ProxyPort
                    value=Signal::derive(move || entry.with(|e| e.port.to_string()))
                    commit=port_commit
                    size=InputSize::Number
                />
                <TypedField
                    id=dom_id("user")
                    label=Key::ProxyUser
                    value=Signal::derive(move || entry.with(|e| e.username.clone().unwrap_or_default()))
                    commit=user_commit
                    size=InputSize::Short
                    placeholder=Some(Key::ProxyNoUser)
                />
                <Show
                    when=has_user
                    fallback=move || view! {
                        // No field without a user name (the engine would not use the
                        // password), but a password stored earlier can still be removed.
                        <div class="setting-row">
                            <span class="setting-label">{move || t(Key::PromptPasswordLabel)}</span>
                            <div class="setting-control">
                                <p class="field-hint">{move || t(Key::ProxyPasswordNeedsUser)}</p>
                                <div class="setting-line">
                                    <button
                                        type="button"
                                        class="button button-quiet"
                                        // Without a host it cannot be switched on; one that is on
                        // (a hand-edited file) can always be switched off.
                        disabled=move || !editable.get() || (!has_host() && !entry.with(|e| e.enabled))
                                        on:click=forget_password
                                    >
                                        {move || t(Key::RemoveStoredPassword)}
                                    </button>
                                </div>
                            </div>
                        </div>
                    }
                >
                    <Row id=dom_id("password") label=Key::PromptPasswordLabel hint=Some(Key::ProxyPasswordHint)>
                        <PasswordInput id=dom_id("password") value=password/>
                        <button
                            type="button"
                            class="button"
                            // Without a host it cannot be switched on; one that is on
                        // (a hand-edited file) can always be switched off.
                        disabled=move || !editable.get() || (!has_host() && !entry.with(|e| e.enabled)) || password.with(String::is_empty)
                            on:click=save_password
                        >
                            {move || t(Key::SavePassword)}
                        </button>
                        <button
                            type="button"
                            class="button button-quiet"
                            // Without a host it cannot be switched on; one that is on
                        // (a hand-edited file) can always be switched off.
                        disabled=move || !editable.get() || (!has_host() && !entry.with(|e| e.enabled))
                            on:click=forget_password
                        >
                            {move || t(Key::RemoveStoredPassword)}
                        </button>
                    </Row>
                </Show>
                <Show when=move || old_password_removed.with(|rows| rows.contains(&id))>
                    <p class="row-warning" role="status">{move || t(Key::ProxyOldPasswordRemoved)}</p>
                </Show>
                {move || status.get().map(|key| view! { <p class=status_class(key) role="status">{move || t(key)}</p> })}
            </div>
        </li>
    }
}
