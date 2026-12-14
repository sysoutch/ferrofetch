//! Putting text on the clipboard (Copy URL). Reading is never done here (a paste
//! brings its own text).

use leptos::task::spawn_local;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::i18n::Key;
use crate::state::notices::{self, ToastKind};
use crate::state::stores;

/// Copies `text` and says so; a refusal becomes a failure notice.
///
/// The page's own copy command is tried first: it needs no clipboard permission, only
/// the click that runs this (a web view may grant `clipboard.writeText` or not). The
/// clipboard API is the fallback.
pub fn copy_text(text: String) {
    if copy_with_command(&text) {
        copied();
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let promise = window.navigator().clipboard().write_text(&text);
    spawn_local(async move {
        match JsFuture::from(promise).await {
            Ok(_) => copied(),
            Err(error) => notices::action_failed(
                error
                    .as_string()
                    .or_else(|| {
                        js_sys::Reflect::get(&error, &"message".into())
                            .ok()
                            .and_then(|m| m.as_string())
                    })
                    .unwrap_or_default(),
            ),
        }
    });
}

fn copied() {
    stores()
        .notices
        .push(ToastKind::Success, Key::UrlCopied, Vec::new(), false);
}

/// Selects `text` in a field that exists for a moment and runs the copy command.
fn copy_with_command(text: &str) -> bool {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return false;
    };
    let Some(body) = document.body() else {
        return false;
    };
    let Ok(field) = document
        .create_element("textarea")
        .map(|e| e.unchecked_into::<web_sys::HtmlTextAreaElement>())
    else {
        return false;
    };
    // Focus moves to the field and back; remember where it was.
    let before = document
        .active_element()
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    field.set_value(text);
    let _ = field.set_attribute("readonly", "");
    let _ = field.set_attribute("aria-hidden", "true");
    field.set_class_name("visually-hidden");
    let _ = body.append_child(&field);
    field.select();
    let ok = document
        .dyn_ref::<web_sys::HtmlDocument>()
        .and_then(|d| d.exec_command("copy").ok())
        .unwrap_or(false);
    field.remove();
    if let Some(before) = before {
        let _ = before.focus();
    }
    ok
}
