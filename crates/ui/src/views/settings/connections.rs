//! Connections: the proxy list, the timeouts and the user agent.
//!
//! Proxies are tried in order: the first enabled one is used, the next only when it
//! cannot be reached. A proxy's password lives in the credential store under its
//! address (host and port) and never in the settings; this page can only replace or
//! remove it (`set_proxy_password`), never read it, and the engine uses it only with a
//! user name, so the field is offered only then.
//!
//! Rows have an identity of their own (`RowIds`) that follows the entry through moves
//! and removals, so what a row holds (a typed password, its notes) never lands on
//! another proxy; edits find their entry's place when they are made. When a removal or
//! an address edit leaves a stored password that no entry uses any more
//! (`stale_proxy_passwords`), it is deleted, and the row or the dialog says so.

use std::sync::Arc;

use ferrofetch_shared::view::amounts::parse_whole;
use ferrofetch_shared::view::list_edit::move_item;
use ferrofetch_shared::{
    check_proxy_host, check_proxy_port, default_user_agent, stale_proxy_passwords, ProxyEntry,
    ProxyKind,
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

/// The rows' identities, in list order, beside the proxies (which carry none). Every
/// list edit on this page changes both together; a list changed elsewhere (a report from
/// the engine with another length) gets fresh identities.
#[derive(Clone, Copy)]
struct RowIds {
    ids: RwSignal<Vec<u64>>,
    next: StoredValue<u64>,
}

impl RowIds {
    fn new(len: usize) -> Self {
        let rows = Self {
            ids: RwSignal::new(Vec::new()),
            next: StoredValue::new(0),
        };
        rows.renew(len);
        rows
    }

    fn fresh(&self) -> u64 {
        let id = self.next.get_value();
        self.next.set_value(id + 1);
        id
    }

    fn renew(&self, len: usize) {
        let ids = (0..len).map(|_| self.fresh()).collect();
        self.ids.set(ids);
    }

    /// The place of row `id` in the list now; `None` once it is gone.
    fn index_of(&self, id: u64) -> Option<usize> {
        self.ids
            .with_untracked(|ids| ids.iter().position(|x| *x == id))
    }
}

#[component]
fn ProxyList() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let proxies = Memo::new(move |_| settings.current.with(|s| s.connection.proxies.clone()));
    let len = Signal::derive(move || proxies.with(Vec::len));
    let rows = RowIds::new(proxies.get_untracked().len());
    // A list changed elsewhere: the rows start over.
    Effect::new(move |_| {
        let count = len.get();
        if rows.ids.with_untracked(Vec::len) != count {
            rows.renew(count);
        }
    });
    // Only this page edits the proxy list, so a list edit may set the whole list.
    let set_list =
        move |list: Vec<ProxyEntry>| settings.change(move |s| s.connection.proxies = list.clone());
    let move_to = Callback::new(move |(from, to): (usize, usize)| {
        let mut list = proxies.get_untracked();
        if from >= list.len() {
            return;
        }
        move_item(&mut list, from, to);
        rows.ids.update(|ids| move_item(ids, from, to));
        set_list(list);
    });
    let drag = DragState::new(LIST_ID, move_to);
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let add = move |_| {
        let mut list = proxies.get_untracked();
        // Off until it has a host: an entry without one cannot be used.
        list.push(ProxyEntry {
            enabled: false,
            kind: ProxyKind::Http,
            host: String::new(),
            port: DEFAULT_PROXY_PORT,
            username: None,
        });
        let id = rows.fresh();
        rows.ids.update(|ids| ids.push(id));
        set_list(list);
    };
    view! {
        <section class="settings-group" aria-labelledby="proxies-title">
            <h3 class="group-title" id="proxies-title">{move || t(Key::Proxies)}</h3>
            <p class="page-note">{move || t(Key::ProxiesNote)}</p>
            <ul class="card-list" id=LIST_ID>
                <For each=move || rows.ids.get() key=|id| *id let:id>
                    <ProxyRow
                        id=id
                        rows=rows
                        proxies=proxies
                        len=len
                        drag=drag
                        move_to=move_to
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

/// What a row says about its stored password after an address edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AddressNote {
    /// The old address's password was deleted: enter it again.
    OldRemoved,
    /// The old address is still used by another entry, so nothing was deleted; the new
    /// address has no password yet.
    EnterAgain,
}

#[component]
fn ProxyRow(
    id: u64,
    rows: RowIds,
    proxies: Memo<Vec<ProxyEntry>>,
    len: Signal<usize>,
    drag: DragState,
    move_to: Callback<(usize, usize)>,
    confirm: RwSignal<Option<ConfirmRequest>>,
) -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let index = Memo::new(move |_| rows.ids.with(|ids| ids.iter().position(|x| *x == id)));
    let place = Signal::derive(move || index.get().unwrap_or_default());
    let entry = Memo::new(move |_| {
        let at = index.get();
        proxies.with(|list| at.and_then(|i| list.get(i).cloned()).unwrap_or_default())
    });
    // The row's entry, found by the row's identity when the edit is made; a row that is
    // gone edits nothing.
    let edit = move |change: Box<dyn Fn(&mut ProxyEntry)>| {
        let Some(at) = rows.index_of(id) else { return };
        let change: std::rc::Rc<dyn Fn(&mut ProxyEntry)> = change.into();
        settings.change(move |s| {
            if let Some(proxy) = s.connection.proxies.get_mut(at) {
                change(proxy);
            }
        });
    };
    let dom_id = move |field: &str| format!("proxy-{id}-{field}");

    let password = RwSignal::new(String::new());
    let status = RwSignal::new(None::<Key>);
    let note = RwSignal::new(None::<AddressNote>);
    // A typed password belongs to the entry and the place it was typed for: when the row
    // moves or its address changes before it is saved, it is dropped.
    Effect::new(move |previous: Option<(Option<usize>, String, u16)>| {
        let now = (
            index.get(),
            entry.with(|e| e.host.clone()),
            entry.with(|e| e.port),
        );
        if previous.is_some_and(|p| p != now) {
            password.set(String::new());
        }
        now
    });

    // An address edit: the list before and after decide which stored password no entry
    // uses any more; that one is deleted and the row says so.
    let change_address = move |apply: std::rc::Rc<dyn Fn(&mut ProxyEntry)>| {
        let Some(at) = rows.index_of(id) else { return };
        let before = proxies.get_untracked();
        let mut after = before.clone();
        if let Some(proxy) = after.get_mut(at) {
            apply(proxy);
        }
        if after == before {
            return;
        }
        let had_host = before.get(at).is_some_and(|p| !p.host.trim().is_empty());
        let stale = stale_proxy_passwords(&before, &after);
        let apply_again = apply.clone();
        settings.change(move |s| {
            if let Some(proxy) = s.connection.proxies.get_mut(at) {
                apply_again(proxy);
            }
        });
        status.set(None);
        if stale.is_empty() {
            note.set(had_host.then_some(AddressNote::EnterAgain));
            return;
        }
        for address in stale {
            spawn_local(async move {
                match backend::set_proxy_password(address.host, address.port, None).await {
                    Ok(()) => {
                        note.try_set(Some(AddressNote::OldRemoved));
                    }
                    Err(error) => notices::action_failed(error),
                }
            });
        }
    };

    let host_commit: Commit = {
        let change_address = send_wrapper::SendWrapper::new(change_address);
        Arc::new(move |text: &str| {
            check_proxy_host(text).map_err(FieldError::Problem)?;
            let host = text.trim().to_string();
            change_address(std::rc::Rc::new(move |p: &mut ProxyEntry| {
                p.host = host.clone()
            }));
            Ok(())
        })
    };
    let port_commit: Commit = {
        let change_address = send_wrapper::SendWrapper::new(change_address);
        Arc::new(move |text: &str| {
            let number = parse_whole(text).ok_or(FieldError::NotANumber)?;
            check_proxy_port(number).map_err(FieldError::Problem)?;
            let port = u16::try_from(number).map_err(|_| FieldError::NotANumber)?;
            change_address(std::rc::Rc::new(move |p: &mut ProxyEntry| p.port = port));
            Ok(())
        })
    };
    let user_commit: Commit = {
        let edit = send_wrapper::SendWrapper::new(edit);
        Arc::new(move |text: &str| {
            let user = text.trim().to_string();
            edit(Box::new(move |p| {
                p.username = (!user.is_empty()).then(|| user.clone());
            }));
            Ok(())
        })
    };
    let set_kind = Callback::new(move |kind: ProxyKind| edit(Box::new(move |p| p.kind = kind)));
    let set_enabled = move |on: bool| edit(Box::new(move |p| p.enabled = on));

    let has_host = move || entry.with(|e| check_proxy_host(&e.host).is_ok());
    let has_user =
        move || entry.with(|e| e.username.as_deref().is_some_and(|u| !u.trim().is_empty()));
    // The password goes from this field to the credential store and nowhere else; the
    // field is emptied as soon as it is sent. "Stored" shows only once the store said so.
    let store_password = move |value: Option<String>| {
        let (host, port) = entry.with_untracked(|e| (e.host.trim().to_string(), e.port));
        let done = if value.is_some() {
            Key::ProxyPasswordSaved
        } else {
            Key::ProxyPasswordRemoved
        };
        status.set(None);
        spawn_local(async move {
            match backend::set_proxy_password(host, port, value).await {
                Ok(()) => {
                    status.try_set(Some(done));
                    note.try_set(None);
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
        let Some(at) = rows.index_of(id) else { return };
        let before = proxies.get_untracked();
        let mut after = before.clone();
        after.remove(at);
        let has_address = before.get(at).is_some_and(|p| !p.host.trim().is_empty());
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
                // Decided again now: the list may have changed while the dialog was open.
                let Some(at) = rows.index_of(id) else { return };
                let before = proxies.get_untracked();
                let mut after = before.clone();
                after.remove(at);
                let stale = stale_proxy_passwords(&before, &after);
                rows.ids.update(|ids| {
                    ids.remove(at);
                });
                settings.change(move |s| s.connection.proxies = after.clone());
                for address in stale {
                    crate::state::perform(backend::set_proxy_password(
                        address.host,
                        address.port,
                        None,
                    ));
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
                        disabled=move || !editable.get() || !has_host()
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
                        <div class="setting-row">
                            <span class="setting-label">{move || t(Key::PromptPasswordLabel)}</span>
                            <p class="field-hint setting-control">{move || t(Key::ProxyPasswordNeedsUser)}</p>
                        </div>
                    }
                >
                    <Row id=dom_id("password") label=Key::PromptPasswordLabel hint=Some(Key::ProxyPasswordHint)>
                        <PasswordInput id=dom_id("password") value=password/>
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
                </Show>
                {move || note.get().map(|n| {
                    let key = match n {
                        AddressNote::OldRemoved => Key::ProxyOldPasswordRemoved,
                        AddressNote::EnterAgain => Key::ProxyEnterPasswordAgain,
                    };
                    view! { <p class="row-warning" role="status">{move || t(key)}</p> }
                })}
                {move || status.get().map(|key| view! { <p class="row-status" role="status">{move || t(key)}</p> })}
            </div>
        </li>
    }
}
