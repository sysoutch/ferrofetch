//! How text with links reaches the Add Links dialog besides its toolbar button: a
//! paste anywhere outside a text field, and a drop of text or of a text file on the
//! window. The text opens the dialog, or is added to what it already holds.
//!
//! One drop path everywhere: Ferrofetch's window leaves drops to the page
//! (`dragDropEnabled: false` in `tauri.conf.json`), so in the window as in a browser
//! the page's own `drop` event carries the text or the files. A file is read with its
//! own `text()`, and only when it is text: a `text/` type, or no type and a plain-text
//! extension; anything else gives a short notice and opens nothing.
//!
//! No drag over the window and no drop on it is left to the browser's default, which
//! would open a dropped file or link in place of the app, with one exception: text
//! dropped onto a field one can type into is that field's (`takes_dropped_text`). A
//! drop that cannot be used is refused with a short notice. The shell refuses any
//! navigation away from the app as a second line (`crates/app/src/navigation.rs`).

use ferrofetch_shared::links::MAX_LINK_TEXT_BYTES;
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::components::tree_table::is_text_field;
use crate::i18n::{t, Key};
use crate::state::notices::ToastKind;
use crate::state::stores;

/// The largest dropped file read as a list of links; a real list is far smaller, and a
/// bigger file is refused rather than read into the page.
/// Shared with the shell's clipboard watcher, so both sources stop at the same size.
const MAX_LINK_FILE_BYTES: f64 = MAX_LINK_TEXT_BYTES as f64;
/// Data kinds a drop of links may carry.
const TEXT_TYPE: &str = "text/plain";
const URI_LIST_TYPE: &str = "text/uri-list";
const FILES_TYPE: &str = "Files";
/// MIME type prefix of a file read as text.
const TEXT_MIME_PREFIX: &str = "text/";
/// Extensions of a file without a type that is still read as text (lists of links).
const TEXT_EXTENSIONS: &[&str] = &["txt", "lst", "urls", "csv"];
/// `<input>` types one types text into; a dropped text belongs to them.
const TYPEABLE_INPUTS: &[&str] = &["text", "search", "url", "email", "tel", "password"];

/// Puts `text` into the Add Links dialog and opens it: after what it holds, if open.
pub fn receive(text: String) {
    if text.trim().is_empty() {
        return;
    }
    let prefs = stores().prefs;
    prefs.add_links_text.update(|held| {
        if held.trim().is_empty() {
            *held = text;
        } else {
            held.push('\n');
            held.push_str(&text);
        }
    });
    prefs.add_links_open.set(true);
}

/// The first modal dialog open now, if any (it owns the keyboard and pastes then).
fn open_dialog() -> Option<web_sys::Element> {
    web_sys::window()?
        .document()?
        .query_selector("dialog[open]")
        .ok()
        .flatten()
}

/// Whether a dialog other than Add Links is open: a drop is then refused with a notice
/// (the user closes it and drops again).
fn other_dialog_open() -> bool {
    open_dialog().is_some_and(|d| !d.class_list().contains("add-links"))
}

/// Whether a drop of text onto `target` keeps its normal meaning: inserting the text
/// into a field the user can type into. That is:
/// - a `textarea` that is neither read-only nor disabled;
/// - an `input` of a text-like type (`TYPEABLE_INPUTS`) that is neither read-only nor
///   disabled;
/// - editable content.
///
/// Anything else (a checkbox, a button, a `select`, a read-only field, the list) does
/// not take dropped text: the window handles the drop.
fn takes_dropped_text(target: Option<web_sys::EventTarget>) -> bool {
    let Some(element) = target.and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) else {
        return false;
    };
    if let Some(area) = element.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return !area.read_only() && !area.disabled();
    }
    if let Some(input) = element.dyn_ref::<web_sys::HtmlInputElement>() {
        let kind = input.type_().to_ascii_lowercase();
        return TYPEABLE_INPUTS.contains(&kind.as_str()) && !input.read_only() && !input.disabled();
    }
    element.is_content_editable()
}

/// Whether a drag carries files (known while dragging; the files themselves only on
/// drop).
fn carries_files(event: &web_sys::DragEvent) -> bool {
    event.data_transfer().is_some_and(|d| {
        d.types()
            .iter()
            .any(|t| t.as_string().is_some_and(|t| t == FILES_TYPE))
    })
}

fn refuse(why: Key) {
    stores()
        .notices
        .push(ToastKind::Warning, why, Vec::new(), false);
}

/// Whether a drag carries something this window takes: files or text.
fn carries_links(event: &web_sys::DragEvent) -> bool {
    let Some(types) = event.data_transfer().map(|d| d.types()) else {
        return false;
    };
    types.iter().any(|t| {
        t.as_string()
            .is_some_and(|t| t == FILES_TYPE || t == TEXT_TYPE || t == URI_LIST_TYPE)
    })
}

fn read_failed(name: String) {
    stores()
        .notices
        .push(ToastKind::Error, Key::DropReadFailed, vec![name], false);
}

/// Whether a dropped file is text: by its type, or, without one, by its extension.
fn is_text_file(name: &str, kind: &str) -> bool {
    if !kind.is_empty() {
        return kind.starts_with(TEXT_MIME_PREFIX);
    }
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| TEXT_EXTENSIONS.iter().any(|t| ext.eq_ignore_ascii_case(t)))
}

/// Reads a file dropped on the page.
fn read_dropped_file(file: web_sys::File) {
    let name = file.name();
    if !is_text_file(&name, &file.type_()) {
        stores()
            .notices
            .push(ToastKind::Warning, Key::DropNotText, vec![name], false);
        return;
    }
    if file.size() > MAX_LINK_FILE_BYTES {
        read_failed(name);
        return;
    }
    let promise = file.text();
    spawn_local(async move {
        match JsFuture::from(promise)
            .await
            .ok()
            .and_then(|v| v.as_string())
        {
            Some(text) => receive(text),
            None => read_failed(name),
        }
    });
}

#[component]
pub fn LinkIntake() -> impl IntoView {
    let hovering = RwSignal::new(false);

    // Ctrl+V: the page's paste event carries the clipboard text without asking for
    // permission. A text field or an open dialog keeps its own paste.
    let paste = window_event_listener(ev::paste, move |e: web_sys::ClipboardEvent| {
        if is_text_field(e.target()) || open_dialog().is_some() {
            return;
        }
        let Some(text) = e.clipboard_data().and_then(|d| d.get_data("text").ok()) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        e.prevent_default();
        receive(text);
    });

    // Dropping text or files on the window. Every drag over it and every drop on it
    // is the window's, except text going into a field one can type into.
    let over = window_event_listener(ev::dragover, move |e: web_sys::DragEvent| {
        if !carries_files(&e) && takes_dropped_text(e.target()) {
            return;
        }
        // Without this the browser would open a dropped file or link in place of the app.
        e.prevent_default();
        if let Some(data) = e.data_transfer() {
            data.set_drop_effect("copy");
        }
        let usable = carries_links(&e) && !other_dialog_open();
        if hovering.get_untracked() != usable {
            hovering.set(usable);
        }
    });
    let leave = window_event_listener(ev::dragleave, move |e: web_sys::DragEvent| {
        // Only leaving the window ends the hint, not moving between its parts.
        if e.related_target().is_none() {
            hovering.set(false);
        }
    });
    let drop = window_event_listener(ev::drop, move |e: web_sys::DragEvent| {
        hovering.set(false);
        let files: Vec<web_sys::File> = e
            .data_transfer()
            .and_then(|d| d.files())
            .map(|list| (0..list.length()).filter_map(|i| list.get(i)).collect())
            .unwrap_or_default();
        if files.is_empty() && takes_dropped_text(e.target()) {
            return;
        }
        e.prevent_default();
        if other_dialog_open() {
            refuse(Key::DropWhileDialog);
            return;
        }
        if !files.is_empty() {
            files.into_iter().for_each(read_dropped_file);
            return;
        }
        let text = e.data_transfer().and_then(|data| {
            data.get_data(TEXT_TYPE)
                .ok()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| data.get_data(URI_LIST_TYPE).ok())
                .filter(|t| !t.trim().is_empty())
        });
        match text {
            Some(text) => receive(text),
            None => refuse(Key::DropNothingUsable),
        }
    });
    on_cleanup(move || {
        paste.remove();
        over.remove();
        leave.remove();
        drop.remove();
    });

    view! {
        <div class="drop-hint" class:is-active=move || hovering.get() aria-hidden="true">
            <span class="drop-hint-text">{move || t(Key::DropHint)}</span>
        </div>
    }
}
