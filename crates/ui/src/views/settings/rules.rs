//! The rule list both rule pages share: add, edit, duplicate, remove (after asking),
//! reorder (buttons and drag) and switch rules on and off. Only these pages edit the
//! rule lists, so every list edit sets the whole list as the page showed it; settled
//! edits apply again unchanged on newer settings. The editor and the test box are
//! `components::form::rule_editor` and `rule_test`.

use std::sync::Arc;

use ferrofetch_shared::view::format;
use ferrofetch_shared::view::list_edit::move_item;
use ferrofetch_shared::view::rule_draft::RuleDraft;
use ferrofetch_shared::{
    FilterRule, PackagizerRule, RuleActions, RuleConditions, Settings, TextMatch,
};
use leptos::prelude::*;

use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::form::editable;
use crate::components::form::reorder::{DragHandle, DragState, MoveButtons};
use crate::components::form::rule_editor::{EditorRequest, RuleEditor, RuleKind};
use crate::components::form::rule_test::RuleTest;
use crate::components::icon::{Icon, IconName};
use crate::components::tree_table::priority_label;
use crate::i18n::{self, t, Key};
use crate::state::stores;

/// Separates the parts of a rule's summary.
const SUMMARY_SEPARATOR: &str = " · ";

/// What the list needs of a rule of either kind.
pub trait Rule: Clone + PartialEq + Send + Sync + 'static {
    const KIND: RuleKind;
    /// The id of the element holding the rows, for dragging.
    const LIST_ID: &'static str;
    fn list(s: &Settings) -> &Vec<Self>;
    fn list_mut(s: &mut Settings) -> &mut Vec<Self>;
    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
    fn enabled(&self) -> bool;
    fn set_enabled(&mut self, on: bool);
    fn conditions(&self) -> &RuleConditions;
    /// What the rule sets; `None` for a filter rule, which drops links instead.
    fn actions(&self) -> Option<&RuleActions>;
    fn draft(&self) -> RuleDraft;
    /// The rule a checked draft describes; `None` while it has problems.
    fn from_draft(draft: &RuleDraft) -> Option<Self>;
}

impl Rule for PackagizerRule {
    const KIND: RuleKind = RuleKind::Packagizer;
    const LIST_ID: &'static str = "packagizer-rules";
    fn list(s: &Settings) -> &Vec<Self> {
        &s.packagizer
    }
    fn list_mut(s: &mut Settings) -> &mut Vec<Self> {
        &mut s.packagizer
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }
    fn conditions(&self) -> &RuleConditions {
        &self.when
    }
    fn actions(&self) -> Option<&RuleActions> {
        Some(&self.then)
    }
    fn draft(&self) -> RuleDraft {
        RuleDraft::of_packagizer(self, i18n::language())
    }
    fn from_draft(draft: &RuleDraft) -> Option<Self> {
        draft.to_packagizer().ok()
    }
}

impl Rule for FilterRule {
    const KIND: RuleKind = RuleKind::Filter;
    const LIST_ID: &'static str = "filter-rules";
    fn list(s: &Settings) -> &Vec<Self> {
        &s.filters
    }
    fn list_mut(s: &mut Settings) -> &mut Vec<Self> {
        &mut s.filters
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }
    fn conditions(&self) -> &RuleConditions {
        &self.when
    }
    fn actions(&self) -> Option<&RuleActions> {
        None
    }
    fn draft(&self) -> RuleDraft {
        RuleDraft::of_filter(self, i18n::language())
    }
    fn from_draft(draft: &RuleDraft) -> Option<Self> {
        draft.to_filter().ok()
    }
}

fn text_part(label: Key, condition: &Option<TextMatch>) -> Option<String> {
    let (how, text) = match condition.as_ref()? {
        TextMatch::Contains(text) => (Key::SummaryContains, text),
        TextMatch::Wildcard(text) => (Key::SummaryWildcard, text),
        TextMatch::Regex(text) => (Key::SummaryRegex, text),
    };
    Some(format!("{} {} {text}", t(label), t(how)))
}

fn yes_no(on: bool) -> &'static str {
    t(if on { Key::ExtractYes } else { Key::ExtractNo })
}

/// The rule in one line, in the current language: its conditions, then what it sets.
fn summary<R: Rule>(rule: &R) -> String {
    let language = i18n::language();
    let when = rule.conditions();
    let mut parts: Vec<String> = [
        text_part(Key::RuleFileName, &when.file_name),
        text_part(Key::ColHost, &when.host),
        text_part(Key::RuleSourceUrl, &when.source_url),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !when.extensions.is_empty() {
        parts.push(format!(
            "{}: {}",
            t(Key::RuleExtensions),
            when.extensions.join(", ")
        ));
    }
    if let Some(min) = when.min_size {
        parts.push(format!(
            "{} {}",
            t(Key::SummaryAtLeast),
            format::bytes(min, language)
        ));
    }
    if let Some(max) = when.max_size {
        parts.push(format!(
            "{} {}",
            t(Key::SummaryAtMost),
            format::bytes(max, language)
        ));
    }
    if parts.is_empty() {
        parts.push(t(Key::SummaryEveryLink).to_string());
    }
    if let Some(then) = rule.actions() {
        let mut sets = Vec::new();
        if let Some(folder) = &then.save_to {
            sets.push(format!("{}: {folder}", t(Key::PropSaveTo)));
        }
        if let Some(name) = &then.package_name {
            sets.push(format!("{}: {name}", t(Key::AddLinksPackageName)));
        }
        if let Some(p) = then.priority {
            sets.push(format!(
                "{}: {}",
                t(Key::PropPriority),
                t(priority_label(p))
            ));
        }
        for (label, value) in [
            (Key::AddLinksExtract, then.auto_extract),
            (Key::AddLinksAutoStart, then.auto_start),
            (Key::RuleSetEnabled, then.enabled),
        ] {
            if let Some(on) = value {
                sets.push(format!("{}: {}", t(label), yes_no(on)));
            }
        }
        let sets = if sets.is_empty() {
            t(Key::SummaryChangesNothing).to_string()
        } else {
            sets.join(SUMMARY_SEPARATOR)
        };
        return format!("{} → {sets}", parts.join(SUMMARY_SEPARATOR));
    }
    parts.join(SUMMARY_SEPARATOR)
}

/// The list, its add button, the test box and the dialogs of a rule page. A plain
/// function rather than a component: its only parameter is the rule type.
pub fn rule_list<R: Rule>() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let rules = Memo::new(move |_| settings.current.with(|s| R::list(s).clone()));
    let len = Signal::derive(move || rules.with(Vec::len));
    let set_list = move |list: Vec<R>| settings.change(move |s| *R::list_mut(s) = list.clone());
    let move_to = Callback::new(move |(from, to): (usize, usize)| {
        let mut list = rules.get_untracked();
        move_item(&mut list, from, to);
        set_list(list);
    });
    let drag = DragState::new(R::LIST_ID, move_to);
    let editor = RwSignal::new(None::<EditorRequest>);
    let confirm = RwSignal::new(None::<ConfirmRequest>);

    let add = move |_| {
        editor.set(Some(EditorRequest {
            kind: R::KIND,
            title: Key::NewRule,
            draft: RuleDraft::new(i18n::language()),
            on_save: Arc::new(move |draft: RuleDraft| {
                if let Some(rule) = R::from_draft(&draft) {
                    let mut list = rules.get_untracked();
                    list.push(rule);
                    set_list(list);
                }
            }),
        }));
    };

    view! {
        <ul class="card-list" id=R::LIST_ID>
            <For each=move || 0..len.get() key=|index| *index let:index>
                {
                    let rule = Memo::new(move |_| rules.with(|list| list.get(index).cloned()));
                    let name = move || rule.with(|r| r.as_ref().map(|r| r.name().to_string()).unwrap_or_default());
                    let line = move || rule.with(|r| r.as_ref().map(summary).unwrap_or_default());
                    let check_id = format!("{}-{index}-on", R::LIST_ID);
                    let toggle = move |on: bool| {
                        let mut list = rules.get_untracked();
                        if let Some(r) = list.get_mut(index) {
                            r.set_enabled(on);
                        }
                        set_list(list);
                    };
                    let edit = move |_| {
                        let Some(current) = rule.get_untracked() else { return };
                        editor.set(Some(EditorRequest {
                            kind: R::KIND,
                            title: Key::EditRule,
                            draft: current.draft(),
                            on_save: Arc::new(move |draft: RuleDraft| {
                                let Some(changed) = R::from_draft(&draft) else { return };
                                let mut list = rules.get_untracked();
                                if let Some(at) = list.iter().position(|r| *r == current) {
                                    list[at] = changed;
                                    set_list(list);
                                }
                            }),
                        }));
                    };
                    let duplicate = move |_| {
                        let Some(mut copy) = rule.get_untracked() else { return };
                        copy.set_name(format!("{} {}", copy.name(), t(Key::CopySuffix)));
                        let mut list = rules.get_untracked();
                        list.insert((index + 1).min(list.len()), copy);
                        set_list(list);
                    };
                    let ask_remove = move |_| {
                        let Some(gone) = rule.get_untracked() else { return };
                        confirm.set(Some(ConfirmRequest {
                            title: Key::RemoveRuleTitle,
                            text: Key::RemoveRuleText,
                            confirm: Key::RemoveRule,
                            counts: Vec::new(),
                            option: None,
                            deletes: true,
                            on_confirm: Arc::new(move |_| {
                                let mut list = rules.get_untracked();
                                if let Some(at) = list.iter().position(|r| *r == gone) {
                                    list.remove(at);
                                    set_list(list);
                                }
                            }),
                        }));
                    };
                    view! {
                        <li
                            class="card rule-card"
                            class:is-moving=move || drag.is_moving(index)
                            class:is-off=move || rule.with(|r| r.as_ref().is_some_and(|r| !r.enabled()))
                            data-row=index.to_string()
                            data-drop=move || drag.marker(index)
                        >
                            <div class="card-head">
                                <DragHandle index=index drag=drag/>
                                <input
                                    id=check_id
                                    type="checkbox"
                                    class="rule-check"
                                    aria-label=move || format!("{}: {}", t(Key::RuleEnabled), name())
                                    disabled=move || !editable.get()
                                    prop:checked=move || rule.with(|r| r.as_ref().is_some_and(|r| r.enabled()))
                                    on:change=move |event| toggle(event_target_checked(&event))
                                />
                                <div class="rule-text">
                                    <span class="card-title">
                                        <span class="rule-number">{index + 1}"."</span>
                                        " "
                                        {name}
                                    </span>
                                    <span class="card-detail rule-summary">{line}</span>
                                </div>
                                <span class="edit-row-gap"></span>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=move || t(Key::EditRule)
                                    title=move || t(Key::EditRule)
                                    disabled=move || !editable.get()
                                    on:click=edit
                                >
                                    <Icon name=IconName::Edit/>
                                </button>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=move || t(Key::DuplicateRule)
                                    title=move || t(Key::DuplicateRule)
                                    disabled=move || !editable.get()
                                    on:click=duplicate
                                >
                                    <Icon name=IconName::Duplicate/>
                                </button>
                                <MoveButtons index=index len=len on_move=move_to/>
                                <button
                                    type="button"
                                    class="icon-button"
                                    aria-label=move || t(Key::RemoveRule)
                                    title=move || t(Key::RemoveRule)
                                    disabled=move || !editable.get()
                                    on:click=ask_remove
                                >
                                    <Icon name=IconName::Trash/>
                                </button>
                            </div>
                        </li>
                    }
                }
            </For>
        </ul>
        <Show when=move || rules.with(Vec::is_empty)>
            <p class="field-hint">{move || t(Key::RulesEmpty)}</p>
        </Show>
        <div class="add-bar">
            <button type="button" class="button" disabled=move || !editable.get() on:click=add>
                <Icon name=IconName::Add/>
                {move || t(Key::AddRule)}
            </button>
        </div>
        <RuleTest kind=R::KIND/>
        <RuleEditor request=editor/>
        <ConfirmDialog request=confirm/>
    }
}
