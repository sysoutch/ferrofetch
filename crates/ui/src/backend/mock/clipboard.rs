//! The shell's `copy_text`, done by the browser: the page's own copy command first (it
//! needs no clipboard permission, only the click that led here), the clipboard API as
//! the fallback.

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

pub async fn copy_text(text: &str) -> Result<(), String> {
    if copy_with_command(text) {
        return Ok(());
    }
    let window = web_sys::window().ok_or("No window to copy from.")?;
    let promise = window.navigator().clipboard().write_text(text);
    JsFuture::from(promise).await.map(|_| ()).map_err(|error| {
        error
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &"message".into())
                    .ok()
                    .and_then(|m| m.as_string())
            })
            .unwrap_or_default()
    })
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
