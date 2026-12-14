//! The real shell: `window.__TAURI__.core.invoke` and `window.__TAURI__.event.listen`
//! (the shell sets `withGlobalTauri`, so no JavaScript package is needed).

use std::cell::RefCell;

use async_trait::async_trait;
use ferrofetch_shared::{EngineEvent, EVENT_ENGINE, EVENT_RESYNC};
use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use super::{check_command, Backend};

/// The global the shell injects into its web view.
const TAURI_GLOBAL: &str = "__TAURI__";
/// Field of a Tauri event object that holds what the shell emitted.
const EVENT_PAYLOAD: &str = "payload";
/// Field of an engine event's JSON that names its kind (serde's adjacent tag).
const EVENT_KIND: &str = "type";
/// What the web view sends when files are dropped on the window (Tauri 2's
/// `DRAG_DROP_EVENT`): `{ paths: [..], position }`. With the window's default drag and
/// drop handling the page itself never sees a drop of files, nor of text: on Windows
/// the web view's drop target accepts only files and turns everything else away.
const DRAG_DROP_EVENT: &str = "tauri://drag-drop";
/// Files dragged into the window, and dragged out again (Tauri 2's names).
const DRAG_ENTER_EVENT: &str = "tauri://drag-enter";
const DRAG_LEAVE_EVENT: &str = "tauri://drag-leave";
/// Field of a drag-drop payload that lists the dropped paths.
const DROP_PATHS: &str = "paths";

#[wasm_bindgen]
extern "C" {
    // Resolved when called, not when the module loads, so the page still loads in a
    // plain browser where the global is missing.
    #[wasm_bindgen(js_namespace = ["__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["__TAURI__", "event"], js_name = listen)]
    fn tauri_listen(event: &str, handler: &Closure<dyn FnMut(JsValue)>) -> js_sys::Promise;
}

/// True inside Ferrofetch's window.
pub fn is_available() -> bool {
    web_sys::window()
        .map(|w| js_sys::Reflect::has(&w, &JsValue::from_str(TAURI_GLOBAL)).unwrap_or(false))
        .unwrap_or(false)
}

pub struct TauriBackend {
    /// `listen` registrations not yet confirmed by the shell. Every call waits for them
    /// first, so the first `snapshot` is only taken once events are being received and
    /// nothing between the two is lost.
    pending_listens: RefCell<Vec<js_sys::Promise>>,
}

impl TauriBackend {
    pub fn new() -> Self {
        Self {
            pending_listens: RefCell::new(Vec::new()),
        }
    }

    fn listen(&self, event: &str, mut handler: impl FnMut(JsValue) + 'static) {
        let closure = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| handler(e));
        let promise = tauri_listen(event, &closure);
        // The listeners serve the whole life of the page, which has no teardown, so the
        // closure is handed to JavaScript for good.
        closure.forget();
        self.pending_listens.borrow_mut().push(promise);
    }

    async fn listens_registered(&self) -> Result<(), String> {
        let pending: Vec<js_sys::Promise> = self.pending_listens.borrow_mut().drain(..).collect();
        for promise in pending {
            JsFuture::from(promise).await.map_err(js_error)?;
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl Backend for TauriBackend {
    async fn call(&self, cmd: &'static str, args: Value) -> Result<Value, String> {
        check_command(cmd);
        self.listens_registered().await?;
        let args = if args.is_null() {
            Value::Object(Default::default())
        } else {
            args
        };
        // Through JSON text, not serde-wasm-bindgen: plain objects with plain numbers are
        // exactly what the shell's serde expects.
        let js_args = js_sys::JSON::parse(&args.to_string()).map_err(js_error)?;
        let result = tauri_invoke(cmd, js_args).await.map_err(js_error)?;
        if result.is_undefined() || result.is_null() {
            return Ok(Value::Null);
        }
        let text: String = js_sys::JSON::stringify(&result).map_err(js_error)?.into();
        // Never the parser's message: it can quote part of the answer.
        serde_json::from_str(&text).map_err(|_| format!("The answer to `{cmd}` could not be read."))
    }

    fn on_event(&self, f: Box<dyn Fn(EngineEvent)>) {
        self.listen(EVENT_ENGINE, move |event| match decode_event(&event) {
            Ok(engine_event) => f(engine_event),
            Err(e) => web_sys::console::error_1(&JsValue::from_str(&e)),
        });
    }

    fn on_resync(&self, f: Box<dyn Fn()>) {
        self.listen(EVENT_RESYNC, move |_| f());
    }

    fn on_file_drop(&self, f: Box<dyn Fn(Vec<String>)>) {
        self.listen(DRAG_DROP_EVENT, move |event| {
            let paths = js_sys::Reflect::get(&event, &JsValue::from_str(EVENT_PAYLOAD))
                .and_then(|payload| js_sys::Reflect::get(&payload, &JsValue::from_str(DROP_PATHS)))
                .ok()
                .filter(|paths| paths.is_array())
                .map(|paths| {
                    js_sys::Array::from(&paths)
                        .iter()
                        .filter_map(|p| p.as_string())
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default();
            if !paths.is_empty() {
                f(paths);
            }
        });
    }

    fn on_file_hover(&self, f: Box<dyn Fn(bool)>) {
        let f = std::rc::Rc::new(f);
        let entered = std::rc::Rc::clone(&f);
        self.listen(DRAG_ENTER_EVENT, move |_| entered(true));
        let left = std::rc::Rc::clone(&f);
        self.listen(DRAG_LEAVE_EVENT, move |_| left(false));
        self.listen(DRAG_DROP_EVENT, move |_| f(false));
    }
}

fn decode_event(event: &JsValue) -> Result<EngineEvent, String> {
    let payload = js_sys::Reflect::get(event, &JsValue::from_str(EVENT_PAYLOAD))
        .map_err(|_| unreadable(None))?;
    let kind = js_sys::Reflect::get(&payload, &JsValue::from_str(EVENT_KIND))
        .ok()
        .and_then(|k| k.as_string());
    let text: String = js_sys::JSON::stringify(&payload)
        .map_err(|_| unreadable(kind.as_deref()))?
        .into();
    // Never the payload or serde's message: both can quote values, and events carry
    // archive passwords and login names.
    serde_json::from_str(&text).map_err(|_| unreadable(kind.as_deref()))
}

/// What the console learns about an event that could not be read: only its kind.
fn unreadable(kind: Option<&str>) -> String {
    format!(
        "An engine event could not be read (kind: {}).",
        kind.unwrap_or("unknown")
    )
}

/// The shell rejects with the command's error string; anything else is shown as JSON.
fn js_error(value: JsValue) -> String {
    value.as_string().unwrap_or_else(|| {
        js_sys::JSON::stringify(&value)
            .map(String::from)
            .unwrap_or_default()
    })
}
