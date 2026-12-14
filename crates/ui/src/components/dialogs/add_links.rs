//! The Add Links dialog, opened by the toolbar button, by a paste outside a text field
//! and by dropping text or a text file on the window (`link_intake.rs`). It counts the
//! distinct links in its text while typing (`ferrofetch_shared::links::find_urls`, the
//! engine's own reader; the engine still drops links its lists already have) and sends
//! the text with the choices made here. OK is disabled while no link is found.
//!
//! The text lives in the text area itself: typing never sets it from state (a long
//! list would be copied on every key). The count follows a short pause in typing
//! (`COUNT_PAUSE`), at once after a paste or a drop. Text arriving from outside (a
//! paste elsewhere, a drop: `prefs.add_links_text`) is added to the area and counted
//! at once.
//!
//! The dialog closes as soon as the call is sent; a failure becomes a notice. Its text
//! and choices are cleared whenever it closes, so it never reopens with stale text; a
//! stray Escape does not lose a typed list: with text in it, Escape asks first.

use ferrofetch_shared::links::find_urls;
use ferrofetch_shared::{AddLinksRequest, Priority};
use std::time::Duration;

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use crate::backend;
use crate::components::modal::Modal;
use crate::components::password_input::PasswordInput;
use crate::components::tree_table::priority_label;
use crate::i18n::{t, Key};
use crate::state::{notices, perform, stores, Tab};

const TITLE_ID: &str = "add-links-title";
const TEXT_ID: &str = "add-links-text";
const SAVE_TO_ID: &str = "add-links-save-to";
const RECENT_ID: &str = "add-links-recent";
const NAME_ID: &str = "add-links-name";
const PASSWORD_ID: &str = "add-links-password";
const PRIORITY_ID: &str = "add-links-priority";
const EXTRACT_ID: &str = "add-links-extract";
const START_ID: &str = "add-links-start";
/// How long typing must pause before the links are counted again.
const COUNT_PAUSE: Duration = Duration::from_millis(300);
/// `InputEvent.inputType` values of text put in at once, counted without waiting.
const INSERTED_AT_ONCE: &[&str] = &["insertFromPaste", "insertFromDrop"];
/// The priority levels, highest first, as the select lists them.
const PRIORITIES: [Priority; 5] = [
    Priority::Highest,
    Priority::Higher,
    Priority::Default,
    Priority::Lower,
    Priority::Lowest,
];

/// Whether to extract after download: as the settings say, or this time yes or no.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Extract {
    AsSettings,
    Yes,
    No,
}

impl Extract {
    const ALL: [Extract; 3] = [Extract::AsSettings, Extract::Yes, Extract::No];

    fn value(self) -> &'static str {
        match self {
            Extract::AsSettings => "settings",
            Extract::Yes => "yes",
            Extract::No => "no",
        }
    }

    fn label(self) -> Key {
        match self {
            Extract::AsSettings => Key::ExtractAsSettings,
            Extract::Yes => Key::ExtractYes,
            Extract::No => Key::ExtractNo,
        }
    }

    /// `AddLinksRequest.auto_extract`: `None` leaves it to the settings.
    fn request(self) -> Option<bool> {
        match self {
            Extract::AsSettings => None,
            Extract::Yes => Some(true),
            Extract::No => Some(false),
        }
    }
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

/// A field's text, or `None` when it is blank.
fn given(text: String) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[component]
pub fn AddLinksDialog() -> impl IntoView {
    let s = stores();
    let prefs = s.prefs;
    let recent = s.recent_folders;
    let open = prefs.add_links_open;
    let text = prefs.add_links_text;
    let save_to = RwSignal::new(String::new());
    let package_name = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let priority = RwSignal::new(Priority::Default);
    let extract = RwSignal::new(Extract::AsSettings);
    let auto_start = RwSignal::new(false);
    let asking_discard = RwSignal::new(false);
    let text_area = NodeRef::<html::Textarea>::new();
    let keep_button = NodeRef::<html::Button>::new();

    // The distinct links in the text area, as last counted.
    let found = RwSignal::new(0usize);
    let pending_count = StoredValue::new(None::<TimeoutHandle>);
    let area_text = move || {
        text_area
            .get_untracked()
            .map(|area| area.value())
            .unwrap_or_default()
    };
    let count_now = move || {
        if let Some(handle) = pending_count.try_get_value().flatten() {
            handle.clear();
            pending_count.set_value(None);
        }
        let n = find_urls(&area_text()).len();
        if found.get_untracked() != n {
            found.set(n);
        }
    };
    let count_later = move || {
        if let Some(handle) = pending_count.get_value() {
            handle.clear();
        }
        let handle = set_timeout_with_handle(
            move || {
                // The dialog may have gone meanwhile (`try_set_value` hands the value
                // back when it has).
                if pending_count.try_set_value(None).is_none() {
                    count_now();
                }
            },
            COUNT_PAUSE,
        )
        .ok();
        pending_count.set_value(handle);
    };
    on_cleanup(move || {
        if let Some(handle) = pending_count.try_get_value().flatten() {
            handle.clear();
        }
    });
    // Text from outside (a paste elsewhere, a drop) goes after what the area holds.
    Effect::new(move |_| {
        let incoming = text.get();
        if incoming.is_empty() {
            return;
        }
        let Some(area) = text_area.get() else { return };
        let held = area.value();
        if held.trim().is_empty() {
            area.set_value(&incoming);
        } else {
            area.set_value(&format!("{held}\n{incoming}"));
        }
        text.set(String::new());
        count_now();
    });
    let default_folder = move || s.settings.current.with(|s| s.general.download_dir.clone());

    // Closing clears everything, so the next opening starts fresh.
    let close = move || {
        open.set(false);
        text.set(String::new());
        if let Some(area) = text_area.get_untracked() {
            area.set_value("");
        }
        if let Some(handle) = pending_count.get_value() {
            handle.clear();
            pending_count.set_value(None);
        }
        found.set(0);
        save_to.set(String::new());
        package_name.set(String::new());
        password.set(String::new());
        priority.set(Priority::Default);
        extract.set(Extract::AsSettings);
        auto_start.set(false);
        asking_discard.set(false);
    };
    let keep_editing = move || {
        asking_discard.set(false);
        if let Some(area) = text_area.get_untracked() {
            let _ = area.focus();
        }
    };
    // Escape: with nothing typed it closes; with text it asks first (a second Escape
    // means "keep editing").
    let on_escape = Callback::new(move |_| {
        if asking_discard.get_untracked() {
            keep_editing();
        } else if area_text().trim().is_empty() {
            close();
        } else {
            asking_discard.set(true);
        }
    });
    Effect::new(move |_| {
        if asking_discard.get() {
            if let Some(button) = keep_button.get() {
                let _ = button.focus();
            }
        }
    });
    // Ready to type (or to read a pasted list) as soon as it opens.
    Effect::new(move |_| {
        if open.get() {
            request_animation_frame(move || {
                if let Some(area) = text_area.get_untracked() {
                    let _ = area.focus();
                }
            });
        }
    });

    let submit = move || {
        // A list typed just now may not be counted yet.
        count_now();
        if found.get_untracked() == 0 {
            return;
        }
        let folder = given(save_to.get_untracked());
        let request = AddLinksRequest {
            text: area_text(),
            save_to: folder.clone(),
            package_name: given(package_name.get_untracked()),
            // A password is taken as typed: blanks can be part of it.
            archive_password: Some(password.get_untracked()).filter(|p| !p.is_empty()),
            priority: priority.get_untracked(),
            auto_extract: extract.get_untracked().request(),
            auto_start: auto_start.get_untracked(),
        };
        if let Some(folder) = folder {
            recent.used(&folder);
        }
        perform(backend::add_links(request));
        close();
        prefs.tab.set(Tab::Grabber);
    };

    // The folder picker answers when the user has chosen; nothing waits on it.
    let pick = move |_| {
        spawn_local(async move {
            match backend::pick_folder().await {
                Ok(Some(path)) => {
                    save_to.try_set(path);
                }
                Ok(None) => {}
                Err(error) => notices::action_failed(error),
            }
        })
    };

    let count = move || format!("{}: {}", t(Key::AddLinksFound), found.get());
    let recent_options = move || {
        recent
            .list
            .get()
            .into_iter()
            .map(|folder| {
                let value = folder.clone();
                view! { <option value=value>{folder}</option> }
            })
            .collect_view()
    };

    view! {
        <Modal
            open=open
            on_cancel=on_escape
            labelled_by=TITLE_ID
            class="add-links"
        >
            <form on:submit=move |event| {
                event.prevent_default();
                submit();
            }>
                <h2 id=TITLE_ID class="modal-title">{move || t(Key::AddLinksTitle)}</h2>
                <label class="field-label" for=TEXT_ID>{move || t(Key::AddLinksLabel)}</label>
                <textarea
                    node_ref=text_area
                    id=TEXT_ID
                    class="text-input text-area"
                    spellcheck="false"
                    aria-describedby="add-links-count"
                    on:input=move |event: web_sys::Event| {
                        let at_once = event
                            .dyn_ref::<web_sys::InputEvent>()
                            .and_then(|e| e.input_type().into())
                            .is_some_and(|kind: String| INSERTED_AT_ONCE.contains(&kind.as_str()));
                        if at_once {
                            count_now();
                        } else {
                            count_later();
                        }
                    }
                ></textarea>
                <p id="add-links-count" class="add-links-count" aria-live="polite">
                    {count}
                </p>
                <div class="form-grid">
                    <label class="form-label" for=SAVE_TO_ID>{move || t(Key::AddLinksSaveTo)}</label>
                    <div class="form-control">
                        <input
                            id=SAVE_TO_ID
                            class="text-input"
                            type="text"
                            spellcheck="false"
                            placeholder=default_folder
                            prop:value=move || save_to.get()
                            on:input=move |event| save_to.set(event_target_value(&event))
                        />
                        <button type="button" class="button" on:click=pick>
                            {move || t(Key::PropChooseFolder)}
                        </button>
                    </div>
                    <label class="form-label" for=RECENT_ID>{move || t(Key::AddLinksRecent)}</label>
                    <div class="form-control">
                        <select
                            id=RECENT_ID
                            class="select form-wide"
                            disabled=move || recent.list.with(Vec::is_empty)
                            on:change=move |event| {
                                let chosen = event_target_value(&event);
                                if !chosen.is_empty() {
                                    save_to.set(chosen);
                                }
                            }
                        >
                            // Always back on this entry, so choosing the same folder
                            // again still counts as a change.
                            <option value="" prop:selected=move || { save_to.track(); true }>
                                ""
                            </option>
                            {recent_options}
                        </select>
                    </div>
                    <label class="form-label" for=NAME_ID>{move || t(Key::AddLinksPackageName)}</label>
                    <div class="form-control">
                        <input
                            id=NAME_ID
                            class="text-input"
                            type="text"
                            spellcheck="false"
                            placeholder=move || t(Key::AddLinksPackageNameHint)
                            prop:value=move || package_name.get()
                            on:input=move |event| package_name.set(event_target_value(&event))
                        />
                    </div>
                    <label class="form-label" for=PASSWORD_ID>{move || t(Key::PropPassword)}</label>
                    <div class="form-control">
                        <PasswordInput id=PASSWORD_ID value=password/>
                    </div>
                    <label class="form-label" for=PRIORITY_ID>{move || t(Key::PropPriority)}</label>
                    <div class="form-control">
                        <select
                            id=PRIORITY_ID
                            class="select"
                            on:change=move |event| {
                                let chosen = event_target_value(&event);
                                if let Some(p) = PRIORITIES.into_iter().find(|p| priority_value(*p) == chosen) {
                                    priority.set(p);
                                }
                            }
                        >
                            {PRIORITIES
                                .into_iter()
                                .map(|p| {
                                    view! {
                                        <option value=priority_value(p) prop:selected=move || priority.get() == p>
                                            {move || t(priority_label(p))}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    <label class="form-label" for=EXTRACT_ID>{move || t(Key::AddLinksExtract)}</label>
                    <div class="form-control">
                        <select
                            id=EXTRACT_ID
                            class="select"
                            on:change=move |event| {
                                let chosen = event_target_value(&event);
                                if let Some(e) = Extract::ALL.into_iter().find(|e| e.value() == chosen) {
                                    extract.set(e);
                                }
                            }
                        >
                            {Extract::ALL
                                .into_iter()
                                .map(|e| {
                                    view! {
                                        <option value=e.value() prop:selected=move || extract.get() == e>
                                            {move || t(e.label())}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    <span class="form-label" aria-hidden="true"></span>
                    <div class="form-control">
                        <label class="check-field" for=START_ID>
                            <input
                                id=START_ID
                                type="checkbox"
                                prop:checked=move || auto_start.get()
                                on:change=move |event| auto_start.set(event_target_checked(&event))
                            />
                            <span>{move || t(Key::AddLinksAutoStart)}</span>
                        </label>
                    </div>
                </div>
                <Show
                    when=move || asking_discard.get()
                    fallback=move || {
                        view! {
                            <div class="modal-actions">
                                <span class="modal-actions-gap"></span>
                                <button type="button" class="button button-quiet" on:click=move |_| close()>
                                    {move || t(Key::Cancel)}
                                </button>
                                <button
                                    type="submit"
                                    class="button button-primary"
                                    disabled=move || found.get() == 0
                                >
                                    {move || t(Key::AddLinksSubmit)}
                                </button>
                            </div>
                        }
                    }
                >
                    <div class="modal-actions discard-bar" role="group" aria-labelledby="add-links-discard">
                        <span id="add-links-discard" class="discard-text">
                            {move || t(Key::AddLinksDiscardText)}
                        </span>
                        <span class="modal-actions-gap"></span>
                        <button
                            node_ref=keep_button
                            type="button"
                            class="button"
                            on:click=move |_| keep_editing()
                        >
                            {move || t(Key::AddLinksKeepEditing)}
                        </button>
                        <button type="button" class="button button-danger" on:click=move |_| close()>
                            {move || t(Key::AddLinksDiscard)}
                        </button>
                    </div>
                </Show>
            </form>
        </Modal>
    }
}
