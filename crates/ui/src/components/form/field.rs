//! One settings control per component: a labelled row, a switch, a row of segments, a
//! select, and a typed field. Choices save at once; a typed field saves when its text is
//! committed: Enter, leaving the field, or `SETTINGS_SAVE_DEBOUNCE_MS` without typing;
//! Escape gives up the typed text.
//! Text that is not valid is not saved: the field keeps it, says why, and the last valid
//! value stays in effect. Every control is disabled until the engine's settings are known.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use leptos::prelude::*;

use super::{editable, Commit, FieldError};
use crate::i18n::{t, Key};

/// A pause in typing this long commits the field's text.
pub const SETTINGS_SAVE_DEBOUNCE_MS: u64 = 400;

/// The element id of a field's error text, for `aria-describedby`.
fn error_id(id: &str) -> String {
    format!("{id}-error")
}

/// The element id of a field's hint, for `aria-describedby`.
fn hint_id(id: &str) -> String {
    format!("{id}-hint")
}

/// A form row: the label in the left column, the control and its hint on the right.
#[component]
pub fn Row(
    #[prop(into)] id: String,
    label: Key,
    #[prop(default = None)] hint: Option<Key>,
    children: Children,
) -> impl IntoView {
    let hint = hint.map(|key| {
        view! { <p class="field-hint" id=hint_id(&id)>{move || t(key)}</p> }
    });
    view! {
        <div class="setting-row">
            <label class="setting-label" for=id.clone()>{move || t(label)}</label>
            <div class="setting-control">
                <div class="setting-line">{children()}</div>
                {hint}
            </div>
        </div>
    }
}

/// A yes/no setting as a checkbox with its text beside it; saves at once.
#[component]
pub fn Toggle(
    #[prop(into)] id: String,
    label: Key,
    #[prop(default = None)] hint: Option<Key>,
    #[prop(into)] checked: Signal<bool>,
    set: Callback<bool>,
) -> impl IntoView {
    let editable = editable();
    let described = hint.map(|_| hint_id(&id));
    let hint = hint.map(|key| {
        view! { <p class="field-hint toggle-hint" id=hint_id(&id)>{move || t(key)}</p> }
    });
    let label_for = id.clone();
    view! {
        <div class="setting-row setting-row-toggle">
            <span class="setting-label" aria-hidden="true"></span>
            <div class="setting-control">
                <label class="check-field" for=label_for>
                    <input
                        id=id
                        type="checkbox"
                        disabled=move || !editable.get()
                        aria-describedby=described
                        prop:checked=move || checked.get()
                        on:change=move |event| set.run(event_target_checked(&event))
                    />
                    <span>{move || t(label)}</span>
                </label>
                {hint}
            </div>
        </div>
    }
}

/// One choice as a row of segments: radio buttons, so arrow keys move between them.
#[component]
pub fn Choice<T>(
    name: &'static str,
    legend: Key,
    options: Vec<(T, Key)>,
    #[prop(into)] current: Signal<T>,
    choose: Callback<T>,
) -> impl IntoView
where
    T: Copy + PartialEq + Send + Sync + 'static,
{
    let editable = editable();
    view! {
        <fieldset class="choice">
            <legend class="choice-legend">{move || t(legend)}</legend>
            <div class="segments">
                {options
                    .into_iter()
                    .map(|(value, label)| {
                        view! {
                            <label class="segment">
                                <input
                                    type="radio"
                                    disabled=move || !editable.get()
                                    name=name
                                    prop:checked=move || current.get() == value
                                    on:change=move |_| choose.run(value)
                                />
                                <span>{move || t(label)}</span>
                            </label>
                        }
                    })
                    .collect_view()}
            </div>
        </fieldset>
    }
}

/// A choice as a drop-down list; saves at once. Options are told apart by position.
#[component]
pub fn Select<T>(
    #[prop(into)] id: String,
    options: Vec<(T, Key)>,
    #[prop(into)] current: Signal<T>,
    choose: Callback<T>,
    /// Names the select when no row label does (a select inside a list row).
    #[prop(default = None)]
    label: Option<Key>,
) -> impl IntoView
where
    T: Copy + PartialEq + Send + Sync + 'static,
{
    let editable = editable();
    let values: Vec<T> = options.iter().map(|(value, _)| *value).collect();
    view! {
        <select
            id=id
            class="select"
            disabled=move || !editable.get()
            aria-label=move || label.map(t)
            on:change=move |event| {
                let chosen = event_target_value(&event).parse::<usize>().ok();
                if let Some(value) = chosen.and_then(|index| values.get(index)) {
                    choose.run(*value);
                }
            }
        >
            {options
                .into_iter()
                .enumerate()
                .map(|(index, (value, key))| {
                    view! {
                        <option value=index.to_string() prop:selected=move || current.get() == value>
                            {move || t(key)}
                        </option>
                    }
                })
                .collect_view()}
        </select>
    }
}

/// How a typed field's input looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputSize {
    /// As wide as the row allows (folders, user agents).
    #[default]
    Wide,
    /// A number of a few digits.
    Number,
    /// A short text (a port, a user name).
    Short,
}

impl InputSize {
    fn class(self) -> &'static str {
        match self {
            InputSize::Wide => "text-input input-wide",
            InputSize::Number => "text-input input-number",
            InputSize::Short => "text-input input-short",
        }
    }
}

/// The text a typed field holds that is not saved yet, and the pause timer. Shared
/// (and thread-safe, as cleanups require) so taking the field down can still commit it.
#[derive(Clone, Default)]
struct Pending {
    text: Arc<Mutex<Option<String>>>,
    timer: Arc<Mutex<Option<TimeoutHandle>>>,
}

impl Pending {
    fn stop_timer(&self) {
        if let Some(handle) = self.timer.lock().ok().and_then(|mut t| t.take()) {
            handle.clear();
        }
    }

    fn take_text(&self) -> Option<String> {
        self.text.lock().ok().and_then(|mut t| t.take())
    }

    fn set_text(&self, text: Option<String>) {
        if let Ok(mut held) = self.text.lock() {
            *held = text;
        }
    }

    fn set_timer(&self, handle: Option<TimeoutHandle>) {
        if let Ok(mut held) = self.timer.lock() {
            *held = handle;
        }
    }
}

/// A typed setting in its row: an input that commits as described at the top of this
/// file, with the reason under it when the text was refused. `children` go after the
/// input (a folder button, a unit).
#[component]
pub fn TypedField(
    #[prop(into)] id: String,
    label: Key,
    /// The saved value, as text.
    #[prop(into)]
    value: Signal<String>,
    commit: Commit,
    #[prop(default = None)] hint: Option<Key>,
    #[prop(optional)] size: InputSize,
    /// Shown in the empty field (what empty means).
    #[prop(default = None)]
    placeholder: Option<Key>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <Row id=id.clone() label=label hint=hint>
            <TypedInput
                id=id
                value=value
                commit=commit
                size=size
                placeholder=placeholder
                described_by_hint=hint.is_some()
            />
            {children.map(|c| c())}
        </Row>
    }
}

/// The input of a typed field, also used alone where a list row lays out its own
/// labels. Its error text sits right after it.
#[component]
pub fn TypedInput(
    #[prop(into)] id: String,
    #[prop(into)] value: Signal<String>,
    commit: Commit,
    #[prop(optional)] size: InputSize,
    #[prop(default = None)] placeholder: Option<Key>,
    /// Names the input when no row label does.
    #[prop(default = None)]
    label: Option<Key>,
    #[prop(optional)] described_by_hint: bool,
) -> impl IntoView {
    let editable = editable();
    // What the user typed and has not seen saved yet; `None` shows the saved value.
    let draft = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<FieldError>);
    let pending = Pending::default();
    let focused = StoredValue::new(false);
    // Only a real change of the saved text counts, not every settings change.
    let value = Memo::new(move |_| value.get());
    // The saved value changed from elsewhere (a reset, the engine) while the field is
    // not being edited: show it, and drop a refused text and its reason.
    Effect::new(move |_| {
        value.track();
        if !focused.get_value() {
            draft.set(None);
            error.set(None);
        }
    });

    // `leaving`: the field lost focus, so a valid text gives way to the saved value
    // (which may be written differently, such as "1.5" for "1.50").
    let run_commit = {
        let (commit, pending) = (commit.clone(), pending.clone());
        move |text: String, leaving: bool| {
            pending.stop_timer();
            pending.set_text(None);
            match commit(&text) {
                Ok(()) => {
                    error.try_set(None);
                    if leaving {
                        draft.try_set(None);
                    }
                }
                Err(problem) => {
                    error.try_set(Some(problem));
                }
            }
        }
    };
    let on_input = {
        let (pending, run_commit) = (pending.clone(), run_commit.clone());
        move |event: web_sys::Event| {
            let text = event_target_value(&event);
            draft.set(Some(text.clone()));
            pending.stop_timer();
            pending.set_text(Some(text));
            let (later, run_commit) = (pending.clone(), run_commit.clone());
            let handle = set_timeout_with_handle(
                move || {
                    if let Some(text) = later.take_text() {
                        run_commit(text, false);
                    }
                },
                Duration::from_millis(SETTINGS_SAVE_DEBOUNCE_MS),
            )
            .ok();
            pending.set_timer(handle);
        }
    };
    // Enter commits; Escape gives up what was typed and shows the saved value again.
    let on_key = {
        let (run_commit, pending) = (run_commit.clone(), pending.clone());
        move |event: web_sys::KeyboardEvent| match event.key().as_str() {
            "Enter" => {
                event.prevent_default();
                run_commit(event_target_value(&event), false);
            }
            "Escape" if draft.try_get_untracked().flatten().is_some() => {
                // Only this field's edit is undone; a dialog around it stays open.
                event.prevent_default();
                event.stop_propagation();
                pending.stop_timer();
                pending.set_text(None);
                draft.set(None);
                error.set(None);
            }
            _ => {}
        }
    };
    let on_blur = {
        let run_commit = run_commit.clone();
        move |event: web_sys::FocusEvent| {
            // A field taken down while focused (its page left) is blurred after its
            // values are gone; its typed text was committed by the cleanup below.
            focused.try_set_value(false);
            if draft.try_get_untracked().flatten().is_some() {
                run_commit(event_target_value(&event), true);
            }
        }
    };
    // A page left (or the tab switched) during the pause still saves what was typed.
    {
        let pending = pending.clone();
        on_cleanup(move || {
            pending.stop_timer();
            if let Some(text) = pending.take_text() {
                let _ = commit(&text);
            }
        });
    }

    let input_id = id.clone();
    let described = move || {
        let mut ids = Vec::new();
        if described_by_hint {
            ids.push(hint_id(&input_id));
        }
        if error.with(Option::is_some) {
            ids.push(error_id(&input_id));
        }
        (!ids.is_empty()).then(|| ids.join(" "))
    };
    let error_text = {
        let id = error_id(&id);
        move || {
            error.get().map(|problem| {
                view! { <span class="field-error" id=id.clone() role="alert">{problem.text()}</span> }
            })
        }
    };
    view! {
        <input
            id=id
            class=size.class()
            type="text"
            spellcheck="false"
            autocomplete="off"
            disabled=move || !editable.get()
            aria-label=move || label.map(t)
            aria-invalid=move || if error.with(Option::is_some) { "true" } else { "false" }
            aria-describedby=described
            placeholder=move || placeholder.map(t)
            prop:value=move || draft.get().unwrap_or_else(|| value.get())
            on:input=on_input
            on:keydown=on_key
            on:focus=move |_| focused.set_value(true)
            on:blur=on_blur
        />
        {error_text}
    }
}
