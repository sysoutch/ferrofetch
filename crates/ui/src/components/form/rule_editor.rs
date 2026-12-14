//! The rule editor: a dialog over a packagizer or filter rule's draft
//! (`ferrofetch_shared::view::rule_draft`). It covers every condition (file name, host
//! and source URL each as contains, wildcard or regular expression; extensions; a
//! minimum and maximum size with a unit) and, for a packagizer rule, every action, each
//! of which may leave the link's value unchanged. What keeps the rule from being saved
//! (a pattern that does not compile, a size that is not a number) shows at its field
//! while typing, and Save stays off until it is fixed. The rule reaches the settings
//! only on Save.

use std::sync::Arc;

use ferrofetch_shared::view::amounts::ByteUnit;
use ferrofetch_shared::view::rule_draft::{
    DraftField, DraftProblem, MatchKind, RuleDraft, TextDraft, Tri,
};
use ferrofetch_shared::Priority;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::modal::Modal;
use crate::components::tree_table::priority_label;
use crate::i18n::{t, Key};
use crate::state::notices;

const TITLE_ID: &str = "rule-editor-title";

/// Placeholders a folder or package name may use, offered as insert buttons.
pub const PLACEHOLDERS: [&str; 4] = ["<host>", "<package>", "<ext>", "<date:YYYY-MM-DD>"];

/// The priority levels, highest first.
const PRIORITIES: [Priority; 5] = [
    Priority::Highest,
    Priority::Higher,
    Priority::Default,
    Priority::Lower,
    Priority::Lowest,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Packagizer,
    Filter,
}

/// What the editor is opened on.
#[derive(Clone)]
pub struct EditorRequest {
    pub kind: RuleKind,
    /// "New rule" or "Edit rule".
    pub title: Key,
    pub draft: RuleDraft,
    /// Runs on Save with a draft that has no problems.
    pub on_save: Arc<dyn Fn(RuleDraft) + Send + Sync>,
}

#[component]
pub fn RuleEditor(request: RwSignal<Option<EditorRequest>>) -> impl IntoView {
    let close = Callback::new(move |_| request.set(None));
    view! {
        <Modal
            open=Signal::derive(move || request.with(Option::is_some))
            on_cancel=close
            labelled_by=TITLE_ID
            class="rule-editor"
        >
            {move || request.get().map(|req| view! { <EditorBody req=req close=close/> })}
        </Modal>
    }
}

fn match_kind_label(kind: MatchKind) -> Key {
    match kind {
        MatchKind::Off => Key::MatchOff,
        MatchKind::Contains => Key::MatchContains,
        MatchKind::Wildcard => Key::MatchWildcard,
        MatchKind::Regex => Key::MatchRegex,
    }
}

fn tri_label(value: Tri) -> Key {
    match value {
        Tri::Unchanged => Key::LeaveUnchanged,
        Tri::Yes => Key::ExtractYes,
        Tri::No => Key::ExtractNo,
    }
}

fn problem_label(field: DraftField, problem: DraftProblem) -> Key {
    match (field, problem) {
        (DraftField::Name, DraftProblem::NeedsText) => Key::RuleNeedsName,
        (_, DraftProblem::NeedsText) => Key::RuleNeedsText,
        (_, DraftProblem::BadPattern) => Key::RulePatternInvalid,
        (_, DraftProblem::NotANumber) => Key::ProblemNotNumber,
        (_, DraftProblem::DecimalSeparator) => Key::ProblemDecimalSeparator,
        (_, DraftProblem::MinAboveMax) => Key::RuleMinAboveMax,
    }
}

/// The byte offset of a UTF-16 position (what an input's selection counts in).
fn byte_offset(text: &str, utf16: u32) -> usize {
    let mut units = 0u32;
    for (offset, c) in text.char_indices() {
        if units >= utf16 {
            return offset;
        }
        units += c.len_utf16() as u32;
    }
    text.len()
}

/// `token` put into `text` where the input's caret is (at the end when unknown), and
/// where the caret goes after it, in UTF-16 units.
fn insert_at_caret(input: &web_sys::HtmlInputElement, text: &str, token: &str) -> (String, u32) {
    let end_utf16 = text.encode_utf16().count() as u32;
    let start = input.selection_start().ok().flatten().unwrap_or(end_utf16);
    let end = input.selection_end().ok().flatten().unwrap_or(start);
    let (from, to) = (byte_offset(text, start), byte_offset(text, end));
    let joined = format!("{}{token}{}", &text[..from], &text[to..]);
    (joined, start + token.encode_utf16().count() as u32)
}

#[component]
fn EditorBody(req: EditorRequest, close: Callback<()>) -> impl IntoView {
    let kind = req.kind;
    let title = req.title;
    let on_save = req.on_save.clone();
    let draft = RwSignal::new(req.draft);
    let problems = Memo::new(move |_| draft.with(RuleDraft::problems));
    let problem_of = move |field: DraftField| {
        problems.with(|list| {
            list.iter()
                .find(|(f, _)| *f == field)
                .map(|(f, p)| problem_label(*f, *p))
        })
    };
    let error_view = move |field: DraftField, id: &'static str| {
        move || {
            problem_of(field).map(|key| {
                view! { <span class="field-error" id=id role="alert">{move || t(key)}</span> }
            })
        }
    };

    let text_condition = move |field: DraftField,
                               label: Key,
                               id: &'static str,
                               error_id: &'static str,
                               get: fn(&RuleDraft) -> &TextDraft,
                               set: fn(&mut RuleDraft) -> &mut TextDraft| {
        let kind_id = format!("{id}-kind");
        let current = move || draft.with(|d| get(d).kind);
        view! {
            <div class="setting-row">
                <label class="setting-label" for=kind_id.clone()>{move || t(label)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <select
                            id=kind_id
                            class="select"
                            on:change=move |event| {
                                let chosen = event_target_value(&event).parse::<usize>().ok();
                                if let Some(kind) = chosen.and_then(|i| MatchKind::ALL.get(i)) {
                                    draft.update(|d| set(d).kind = *kind);
                                }
                            }
                        >
                            {MatchKind::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(index, kind)| {
                                    view! {
                                        <option value=index.to_string() prop:selected=move || current() == kind>
                                            {move || t(match_kind_label(kind))}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                        <input
                            id=id
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            aria-label=move || t(label)
                            aria-invalid=move || if problem_of(field).is_some() { "true" } else { "false" }
                            aria-describedby=error_id
                            disabled=move || current() == MatchKind::Off
                            prop:value=move || draft.with(|d| get(d).text.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| set(d).text = text);
                            }
                        />
                    </div>
                    {error_view(field, error_id)}
                </div>
            </div>
        }
    };

    let size_row = move |field: DraftField,
                         label: Key,
                         id: &'static str,
                         error_id: &'static str,
                         get: fn(&RuleDraft) -> (&String, ByteUnit),
                         set_text: fn(&mut RuleDraft, String),
                         set_unit: fn(&mut RuleDraft, ByteUnit)| {
        let unit_id = format!("{id}-unit");
        view! {
            <div class="setting-row">
                <label class="setting-label" for=id>{move || t(label)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id=id
                            class="text-input input-number"
                            type="text"
                            inputmode="decimal"
                            autocomplete="off"
                            placeholder=move || t(Key::NoLimit)
                            aria-invalid=move || if problem_of(field).is_some() { "true" } else { "false" }
                            aria-describedby=error_id
                            prop:value=move || draft.with(|d| get(d).0.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| set_text(d, text));
                            }
                        />
                        <select
                            id=unit_id
                            class="select"
                            aria-label=move || t(Key::Unit)
                            on:change=move |event| {
                                let chosen = event_target_value(&event).parse::<usize>().ok();
                                if let Some(unit) = chosen.and_then(|i| ByteUnit::ALL.get(i)) {
                                    draft.update(|d| set_unit(d, *unit));
                                }
                            }
                        >
                            {ByteUnit::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(index, unit)| {
                                    view! {
                                        <option
                                            value=index.to_string()
                                            prop:selected=move || draft.with(|d| get(d).1 == unit)
                                        >
                                            {unit.symbol()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    {error_view(field, error_id)}
                </div>
            </div>
        }
    };

    let conditions = view! {
        <fieldset class="settings-group">
            <legend class="group-title">{move || t(Key::RuleConditions)}</legend>
            <p class="page-note">{move || t(Key::RuleConditionsNote)}</p>
            {text_condition(DraftField::FileName, Key::RuleFileName, "rule-file-name", "rule-file-name-error", |d| &d.file_name, |d| &mut d.file_name)}
            {text_condition(DraftField::Host, Key::ColHost, "rule-host", "rule-host-error", |d| &d.host, |d| &mut d.host)}
            {text_condition(DraftField::SourceUrl, Key::RuleSourceUrl, "rule-source", "rule-source-error", |d| &d.source_url, |d| &mut d.source_url)}
            <div class="setting-row">
                <label class="setting-label" for="rule-extensions">{move || t(Key::RuleExtensions)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id="rule-extensions"
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            aria-describedby="rule-extensions-hint"
                            placeholder=move || t(Key::RuleExtensionsExample)
                            prop:value=move || draft.with(|d| d.extensions.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| d.extensions = text);
                            }
                        />
                    </div>
                    <p class="field-hint" id="rule-extensions-hint">{move || t(Key::RuleExtensionsHint)}</p>
                </div>
            </div>
            {size_row(DraftField::MinSize, Key::RuleMinSize, "rule-min", "rule-min-error", |d| (&d.min_size, d.min_unit), |d, v| d.min_size = v, |d, u| d.min_unit = u)}
            {size_row(DraftField::MaxSize, Key::RuleMaxSize, "rule-max", "rule-max-error", |d| (&d.max_size, d.max_unit), |d, v| d.max_size = v, |d, u| d.max_unit = u)}
        </fieldset>
    };

    let actions = (kind == RuleKind::Packagizer).then(|| view! { <ActionsFields draft=draft/> });

    let save = move |_| {
        if !problems.with(Vec::is_empty) {
            return;
        }
        let chosen = draft.get_untracked();
        close.run(());
        on_save(chosen);
    };

    view! {
        <h2 id=TITLE_ID class="modal-title">{move || t(title)}</h2>
        <div class="rule-editor-body">
            <div class="setting-row">
                <label class="setting-label" for="rule-name">{move || t(Key::RuleName)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id="rule-name"
                            class="text-input input-wide"
                            type="text"
                            autocomplete="off"
                            aria-invalid=move || if problem_of(DraftField::Name).is_some() { "true" } else { "false" }
                            aria-describedby="rule-name-error"
                            prop:value=move || draft.with(|d| d.name.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| d.name = text);
                            }
                        />
                    </div>
                    {error_view(DraftField::Name, "rule-name-error")}
                </div>
            </div>
            <div class="setting-row setting-row-toggle">
                <span class="setting-label" aria-hidden="true"></span>
                <div class="setting-control">
                    <label class="check-field" for="rule-enabled">
                        <input
                            id="rule-enabled"
                            type="checkbox"
                            prop:checked=move || draft.with(|d| d.enabled)
                            on:change=move |event| {
                                let on = event_target_checked(&event);
                                draft.update(|d| d.enabled = on);
                            }
                        />
                        <span>{move || t(Key::RuleEnabled)}</span>
                    </label>
                </div>
            </div>
            {conditions}
            {actions}
        </div>
        <div class="modal-actions">
            <span class="modal-actions-gap"></span>
            <button type="button" class="button button-quiet" on:click=move |_| close.run(())>
                {move || t(Key::Cancel)}
            </button>
            <button
                type="button"
                class="button button-primary"
                disabled=move || !problems.with(Vec::is_empty)
                on:click=save
            >
                {move || t(Key::RuleSave)}
            </button>
        </div>
    }
}

/// A packagizer rule's actions; each may leave the link's value unchanged.
#[component]
fn ActionsFields(draft: RwSignal<RuleDraft>) -> impl IntoView {
    let save_to = NodeRef::<html::Input>::new();
    let package = NodeRef::<html::Input>::new();
    // The folder picker answers when the user has chosen; nothing waits on it.
    let pick = move |_| {
        spawn_local(async move {
            match backend::pick_folder().await {
                Ok(Some(path)) => {
                    draft.try_update(|d| d.save_to = path);
                }
                Ok(None) => {}
                Err(error) => notices::action_failed(error),
            }
        })
    };
    let insert_buttons = move |node: NodeRef<html::Input>,
                               set: fn(&mut RuleDraft, String),
                               get: fn(&RuleDraft) -> String,
                               group: Key| {
        view! {
            <div class="placeholder-bar" role="group" aria-label=move || t(group)>
                {PLACEHOLDERS
                    .into_iter()
                    .map(|token| {
                        view! {
                            <button
                                type="button"
                                class="chip"
                                title=move || t(Key::InsertPlaceholder)
                                on:click=move |_| {
                                    let Some(input) = node.get_untracked() else { return };
                                    let text = draft.with_untracked(get);
                                    let (joined, caret) = insert_at_caret(&input, &text, token);
                                    draft.update(|d| set(d, joined));
                                    let _ = input.focus();
                                    let _ = input.set_selection_range(caret, caret);
                                }
                            >
                                {token}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        }
    };
    let tri_row = move |label: Key,
                        id: &'static str,
                        get: fn(&RuleDraft) -> Tri,
                        set: fn(&mut RuleDraft, Tri)| {
        view! {
            <div class="setting-row">
                <label class="setting-label" for=id>{move || t(label)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <select
                            id=id
                            class="select"
                            on:change=move |event| {
                                let chosen = event_target_value(&event).parse::<usize>().ok();
                                if let Some(value) = chosen.and_then(|i| Tri::ALL.get(i)) {
                                    draft.update(|d| set(d, *value));
                                }
                            }
                        >
                            {Tri::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(index, value)| {
                                    view! {
                                        <option value=index.to_string() prop:selected=move || draft.with(get) == value>
                                            {move || t(tri_label(value))}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                </div>
            </div>
        }
    };
    view! {
        <fieldset class="settings-group">
            <legend class="group-title">{move || t(Key::RuleActions)}</legend>
            <p class="page-note">{move || t(Key::RuleActionsNote)}</p>
            <div class="setting-row">
                <label class="setting-label" for="rule-save-to">{move || t(Key::PropSaveTo)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id="rule-save-to"
                            node_ref=save_to
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            placeholder=move || t(Key::LeaveUnchanged)
                            prop:value=move || draft.with(|d| d.save_to.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| d.save_to = text);
                            }
                        />
                        <button type="button" class="button" on:click=pick>
                            {move || t(Key::PropChooseFolder)}
                        </button>
                    </div>
                    {insert_buttons(save_to, |d, v| d.save_to = v, |d| d.save_to.clone(), Key::PlaceholdersFolder)}
                </div>
            </div>
            <div class="setting-row">
                <label class="setting-label" for="rule-package">{move || t(Key::AddLinksPackageName)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id="rule-package"
                            node_ref=package
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            placeholder=move || t(Key::LeaveUnchanged)
                            prop:value=move || draft.with(|d| d.package_name.clone())
                            on:input=move |event| {
                                let text = event_target_value(&event);
                                draft.update(|d| d.package_name = text);
                            }
                        />
                    </div>
                    {insert_buttons(package, |d, v| d.package_name = v, |d| d.package_name.clone(), Key::PlaceholdersPackage)}
                </div>
            </div>
            <div class="setting-row">
                <label class="setting-label" for="rule-priority">{move || t(Key::PropPriority)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <select
                            id="rule-priority"
                            class="select"
                            on:change=move |event| {
                                let chosen = event_target_value(&event).parse::<usize>().ok();
                                let priority = chosen.and_then(|i| i.checked_sub(1)).and_then(|i| PRIORITIES.get(i)).copied();
                                draft.update(|d| d.priority = priority);
                            }
                        >
                            <option value="0" prop:selected=move || draft.with(|d| d.priority.is_none())>
                                {move || t(Key::LeaveUnchanged)}
                            </option>
                            {PRIORITIES
                                .into_iter()
                                .enumerate()
                                .map(|(index, p)| {
                                    view! {
                                        <option
                                            value=(index + 1).to_string()
                                            prop:selected=move || draft.with(|d| d.priority == Some(p))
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
            {tri_row(Key::AddLinksExtract, "rule-extract", |d| d.auto_extract, |d, v| d.auto_extract = v)}
            {tri_row(Key::AddLinksAutoStart, "rule-start", |d| d.auto_start, |d, v| d.auto_start = v)}
            {tri_row(Key::RuleSetEnabled, "rule-set-enabled", |d| d.set_enabled, |d, v| d.set_enabled = v)}
        </fieldset>
    }
}
