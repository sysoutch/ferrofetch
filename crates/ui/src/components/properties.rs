//! The properties panel under a list: the fields of what is selected. One package:
//! name, folder (with a folder picker), archive password, comment, priority and
//! auto-extract. One link: name, comment, its URL (read-only, copyable) and priority.
//! Several items: the fields they have in common, with a hint where their values
//! differ. A field is sent when it is committed (Enter or leaving it), never per
//! keystroke; the panel then shows what the engine reports, so an edit the engine
//! refuses (it says so in a warning) leaves the old value.

use ferrofetch_shared::{
    LinkId, LinkInfo, LinkPatch, PackageId, PackageInfo, PackagePatch, Priority, Selection,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::clipboard::copy_text;
use crate::components::icon::{Icon, IconName};
use crate::components::tree_table::{priority_label, TableState};
use crate::i18n::{t, Key};
use crate::state::{notices, perform, stores};

const BODY_ID: &str = "props-body";
/// The priority levels, highest first, as the select lists them.
const PRIORITIES: [Priority; 5] = [
    Priority::Highest,
    Priority::Higher,
    Priority::Default,
    Priority::Lower,
    Priority::Lowest,
];

/// A field's value across the selected items.
#[derive(Clone, Debug, PartialEq)]
enum FieldValue<T> {
    Same(T),
    /// The items differ; the field shows a hint and starts empty.
    Mixed,
    /// Nothing to show (the items went away).
    None,
}

impl<T: PartialEq + Clone> FieldValue<T> {
    fn of(values: impl IntoIterator<Item = T>) -> Self {
        let mut out = FieldValue::None;
        for value in values {
            out = match out {
                FieldValue::None => FieldValue::Same(value),
                FieldValue::Same(v) if v == value => FieldValue::Same(v),
                _ => return FieldValue::Mixed,
            };
        }
        out
    }
}

/// Reads `f` of every selected package, tracked.
fn packages_value<T: PartialEq + Clone>(
    ids: &[PackageId],
    f: impl Fn(&PackageInfo) -> T,
) -> FieldValue<T> {
    let lists = stores().lists;
    lists.packages.with(|map| {
        FieldValue::of(
            ids.iter()
                .filter_map(|id| map.get(id))
                .filter_map(|signal| signal.try_with(&f)),
        )
    })
}

/// Reads `f` of every selected link, tracked.
fn links_value<T: PartialEq + Clone>(ids: &[LinkId], f: impl Fn(&LinkInfo) -> T) -> FieldValue<T> {
    let lists = stores().lists;
    lists.links.with(|map| {
        FieldValue::of(
            ids.iter()
                .filter_map(|id| map.get(id))
                .filter_map(|signal| signal.try_with(&f)),
        )
    })
}

/// Both lists' values together, for a field packages and links share.
fn merged<T: PartialEq + Clone>(a: FieldValue<T>, b: FieldValue<T>) -> FieldValue<T> {
    match (a, b) {
        (FieldValue::None, x) | (x, FieldValue::None) => x,
        (FieldValue::Same(x), FieldValue::Same(y)) if x == y => FieldValue::Same(x),
        _ => FieldValue::Mixed,
    }
}

fn package_patch(id: PackageId) -> PackagePatch {
    PackagePatch {
        id,
        name: None,
        save_to: None,
        comment: None,
        archive_password: None,
        auto_extract: None,
    }
}

#[component]
pub fn Properties(table: TableState) -> impl IntoView {
    let prefs = table.prefs;
    let open = Memo::new(move |_| prefs.with(|p| p.properties_open));
    let selection = Memo::new(move |_| table.selection.with(|s| s.to_selection()));
    let count = move || selection.with(|s| s.packages.len() + s.links.len());
    let toggle = move |_| prefs.update(|p| p.properties_open = !p.properties_open);
    view! {
        <section class="props" class:is-open=move || open.get()>
            <h2 class="props-head">
                <button
                    type="button"
                    class="props-toggle"
                    aria-expanded=move || if open.get() { "true" } else { "false" }
                    aria-controls=BODY_ID
                    on:click=toggle
                >
                    <span class="props-chevron" aria-hidden="true"><Icon name=IconName::Chevron/></span>
                    <span>{move || t(Key::Properties)}</span>
                    <Show when=move || { count() > 1 }>
                        <span class="props-count">
                            <span class="count-badge">{count}</span>
                            " "
                            {move || t(Key::PropsSelected)}
                        </span>
                    </Show>
                </button>
            </h2>
            <Show when=move || open.get()>
                <div class="props-body" id=BODY_ID>
                    {move || {
                        let sel = selection.get();
                        view! { <Editor sel=sel table=table/> }
                    }}
                </div>
            </Show>
        </section>
    }
}

#[component]
fn Editor(sel: Selection, table: TableState) -> impl IntoView {
    let Selection { packages, links } = sel.clone();
    if packages.is_empty() && links.is_empty() {
        return view! { <p class="props-hint">{move || t(Key::PropsNothing)}</p> }.into_any();
    }
    let single_package = packages.len() == 1 && links.is_empty();
    let single_link = links.len() == 1 && packages.is_empty();
    let only_packages = links.is_empty();
    let pkgs = StoredValue::new(packages);
    let lnks = StoredValue::new(links);
    let sel = StoredValue::new(sel);
    let _ = table;

    let name_field = (single_package || single_link).then(|| {
        let value = Memo::new(move |_| {
            merged(
                pkgs.with_value(|p| packages_value(p, |p| p.name.clone())),
                lnks.with_value(|l| links_value(l, |l| l.name.clone())),
            )
        });
        let commit = Callback::new(move |name: String| {
            let name = name.trim().to_string();
            if name.is_empty() {
                return;
            }
            for id in pkgs.get_value() {
                perform(backend::update_package(PackagePatch {
                    name: Some(name.clone()),
                    ..package_patch(id)
                }));
            }
            for id in lnks.get_value() {
                perform(backend::update_link(LinkPatch {
                    id,
                    name: Some(name.clone()),
                    comment: None,
                }));
            }
        });
        view! { <TextField id="props-name" label=Key::PropName value=value commit=commit/> }
    });

    let package_fields = only_packages.then(|| {
        let save_to =
            Memo::new(move |_| pkgs.with_value(|p| packages_value(p, |p| p.save_to.clone())));
        let set_folder = Callback::new(move |path: String| {
            let path = path.trim().to_string();
            if path.is_empty() {
                return;
            }
            for id in pkgs.get_value() {
                perform(backend::update_package(PackagePatch {
                    save_to: Some(path.clone()),
                    ..package_patch(id)
                }));
            }
        });
        // The folder picker answers when the user has chosen; nothing waits on it.
        let pick = move |_| {
            spawn_local(async move {
                match backend::pick_folder().await {
                    // The panel may show something else by the time the user has chosen.
                    Ok(Some(path)) => {
                        set_folder.try_run(path);
                    }
                    Ok(None) => {}
                    Err(error) => notices::action_failed(error),
                }
            })
        };
        let password = Memo::new(move |_| {
            pkgs.with_value(|p| {
                packages_value(p, |p| p.archive_password.clone().unwrap_or_default())
            })
        });
        let set_password = Callback::new(move |text: String| {
            // An emptied field clears the password.
            let value = (!text.is_empty()).then_some(text);
            for id in pkgs.get_value() {
                perform(backend::update_package(PackagePatch {
                    archive_password: Some(value.clone()),
                    ..package_patch(id)
                }));
            }
        });
        let auto_extract =
            Memo::new(move |_| pkgs.with_value(|p| packages_value(p, |p| p.auto_extract)));
        let set_auto_extract = move |on: bool| {
            for id in pkgs.get_value() {
                perform(backend::update_package(PackagePatch {
                    auto_extract: Some(on),
                    ..package_patch(id)
                }));
            }
        };
        view! {
            <TextField id="props-save-to" label=Key::PropSaveTo value=save_to commit=set_folder>
                <button type="button" class="button" on:click=pick>
                    {move || t(Key::PropChooseFolder)}
                </button>
            </TextField>
            <PasswordField value=password commit=set_password/>
            <div class="props-row">
                <span class="props-label" aria-hidden="true"></span>
                <label class="check-field">
                    <input
                        type="checkbox"
                        prop:checked=move || auto_extract.get() == FieldValue::Same(true)
                        prop:indeterminate=move || auto_extract.get() == FieldValue::Mixed
                        on:change=move |event| set_auto_extract(event_target_checked(&event))
                    />
                    <span>{move || t(Key::PropAutoExtract)}</span>
                </label>
            </div>
        }
    });

    let comment = Memo::new(move |_| {
        merged(
            pkgs.with_value(|p| packages_value(p, |p| p.comment.clone())),
            lnks.with_value(|l| links_value(l, |l| l.comment.clone())),
        )
    });
    let set_comment = Callback::new(move |text: String| {
        for id in pkgs.get_value() {
            perform(backend::update_package(PackagePatch {
                comment: Some(text.clone()),
                ..package_patch(id)
            }));
        }
        for id in lnks.get_value() {
            perform(backend::update_link(LinkPatch {
                id,
                name: None,
                comment: Some(text.clone()),
            }));
        }
    });

    let url_field = single_link.then(|| {
        let url = Memo::new(move |_| lnks.with_value(|l| links_value(l, |l| l.url.clone())));
        let text = move || match url.get() {
            FieldValue::Same(u) => u,
            _ => String::new(),
        };
        view! {
            <div class="props-row">
                <label class="props-label" for="props-url">{move || t(Key::PropUrl)}</label>
                <div class="props-control">
                    <input id="props-url" class="text-input" type="text" readonly prop:value=text/>
                    <button type="button" class="button" on:click=move |_| copy_text(text())>
                        {move || t(Key::PropCopy)}
                    </button>
                </div>
            </div>
        }
    });

    let priority = Memo::new(move |_| {
        merged(
            pkgs.with_value(|p| packages_value(p, |p| p.priority)),
            lnks.with_value(|l| links_value(l, |l| l.priority)),
        )
    });
    let set_priority = move |p: Priority| perform(backend::set_priority(sel.get_value(), p));

    view! {
        <div class="props-grid">
            {name_field}
            {package_fields}
            <TextField id="props-comment" label=Key::PropComment value=comment commit=set_comment allow_empty=true/>
            {url_field}
            <div class="props-row">
                <label class="props-label" for="props-priority">{move || t(Key::PropPriority)}</label>
                <div class="props-control">
                    <select
                        id="props-priority"
                        class="select"
                        on:change=move |event| {
                            let chosen = event_target_value(&event);
                            if let Some(p) = PRIORITIES.into_iter().find(|p| priority_value(*p) == chosen) {
                                set_priority(p);
                            }
                        }
                    >
                        // Each option says whether it is chosen, so the select is right
                        // however its options and its value arrive.
                        <option
                            value=""
                            disabled
                            hidden=move || priority.get() != FieldValue::Mixed
                            prop:selected=move || priority.get() == FieldValue::Mixed
                        >
                            {move || t(Key::Mixed)}
                        </option>
                        {PRIORITIES
                            .into_iter()
                            .map(|p| {
                                view! {
                                    <option
                                        value=priority_value(p)
                                        prop:selected=move || priority.get() == FieldValue::Same(p)
                                    >
                                        {move || t(priority_label(p))}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </div>
            </div>
        </div>
    }
    .into_any()
}

fn priority_value(p: Priority) -> &'static str {
    match p {
        Priority::Highest => "highest",
        Priority::Higher => "higher",
        Priority::Default => "default",
        Priority::Lower => "lower",
        Priority::Lowest => "lowest",
    }
}

/// A text field that sends its value when committed: Enter, or leaving it with a
/// changed value. Leaving it shows the engine's value again (an edit it refused goes).
#[component]
fn TextField(
    id: &'static str,
    label: Key,
    value: Memo<FieldValue<String>>,
    commit: Callback<String>,
    /// Whether an emptied field is sent (a comment) or ignored (a name, a folder).
    #[prop(optional)]
    allow_empty: bool,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let shown = move || match value.get() {
        FieldValue::Same(v) => v,
        _ => String::new(),
    };
    // What Enter already sent, so the change event that may follow does not send it again.
    let sent = StoredValue::new(None::<String>);
    // A field taken down while focused (the selection changed) is still blurred and
    // may still report a change; by then its reactive values are gone, so every read
    // here is a `try_` read and a gone value means "do nothing".
    let try_commit = move |typed: String| {
        let Some(already) = sent.try_get_value() else {
            return;
        };
        if already.as_deref() == Some(typed.as_str()) {
            return;
        }
        let Some(current) = value.try_get_untracked() else {
            return;
        };
        let unchanged = match current {
            FieldValue::Same(v) => v == typed,
            // Nothing typed into a mixed field changes nothing.
            _ => typed.is_empty(),
        };
        if unchanged || (typed.trim().is_empty() && !allow_empty) {
            return;
        }
        sent.try_set_value(Some(typed.clone()));
        commit.try_run(typed);
    };
    view! {
        <div class="props-row">
            <label class="props-label" for=id>{move || t(label)}</label>
            <div class="props-control">
                <input
                    id=id
                    class="text-input"
                    type="text"
                    spellcheck="false"
                    placeholder=move || if value.get() == FieldValue::Mixed { t(Key::Mixed) } else { "" }
                    prop:value=shown
                    on:focus=move |_| {
                        sent.try_set_value(None);
                    }
                    on:keydown=move |event: web_sys::KeyboardEvent| {
                        if event.key() == "Enter" {
                            event.prevent_default();
                            try_commit(event_target_value(&event));
                        }
                    }
                    on:change=move |event| try_commit(event_target_value(&event))
                    on:blur=move |event: web_sys::FocusEvent| {
                        // Shows the engine's value again; an edit it refused goes.
                        if let Some(shown) = value.try_get_untracked().map(|v| text_of(&v)) {
                            set_target_value(&event, &shown);
                        }
                    }
                />
                {children.map(|c| c())}
            </div>
        </div>
    }
}

fn text_of(value: &FieldValue<String>) -> String {
    match value {
        FieldValue::Same(v) => v.clone(),
        _ => String::new(),
    }
}

fn set_target_value(event: &web_sys::FocusEvent, text: &str) {
    use wasm_bindgen::JsCast;
    if let Some(input) = event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
    {
        input.set_value(text);
    }
}

/// The archive password: hidden unless shown with its button; emptying it clears it.
#[component]
fn PasswordField(value: Memo<FieldValue<String>>, commit: Callback<String>) -> impl IntoView {
    const ID: &str = "props-password";
    let visible = RwSignal::new(false);
    let sent = StoredValue::new(None::<String>);
    let try_commit = move |typed: String| {
        let Some(already) = sent.try_get_value() else {
            return;
        };
        if already.as_deref() == Some(typed.as_str()) {
            return;
        }
        let Some(current) = value.try_get_untracked() else {
            return;
        };
        let unchanged = match current {
            FieldValue::Same(v) => v == typed,
            _ => typed.is_empty(),
        };
        if unchanged {
            return;
        }
        sent.try_set_value(Some(typed.clone()));
        commit.try_run(typed);
    };
    let label = move || {
        if visible.get() {
            t(Key::PropHidePassword)
        } else {
            t(Key::PropShowPassword)
        }
    };
    view! {
        <div class="props-row">
            <label class="props-label" for=ID>{move || t(Key::PropPassword)}</label>
            <div class="props-control">
                <input
                    id=ID
                    class="text-input"
                    type=move || if visible.get() { "text" } else { "password" }
                    autocomplete="off"
                    spellcheck="false"
                    placeholder=move || if value.get() == FieldValue::Mixed { t(Key::Mixed) } else { "" }
                    prop:value=move || match value.get() {
                        FieldValue::Same(v) => v,
                        _ => String::new(),
                    }
                    on:focus=move |_| {
                        sent.try_set_value(None);
                    }
                    on:keydown=move |event: web_sys::KeyboardEvent| {
                        if event.key() == "Enter" {
                            event.prevent_default();
                            try_commit(event_target_value(&event));
                        }
                    }
                    on:change=move |event| try_commit(event_target_value(&event))
                    on:blur=move |event: web_sys::FocusEvent| {
                        // Shows the engine's value again; an edit it refused goes.
                        if let Some(shown) = value.try_get_untracked().map(|v| text_of(&v)) {
                            set_target_value(&event, &shown);
                        }
                    }
                />
                <button
                    type="button"
                    class="icon-button"
                    aria-pressed=move || if visible.get() { "true" } else { "false" }
                    aria-label=label
                    title=label
                    on:click=move |_| visible.update(|v| *v = !*v)
                >
                    <Icon name=IconName::Eye/>
                </button>
            </div>
        </div>
    }
}
