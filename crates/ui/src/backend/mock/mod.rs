//! In-browser stand-in for the shell, used only when `window.__TAURI__` is missing (the
//! page runs from `trunk serve` in a normal browser). It keeps its own model, answers
//! every command in `COMMAND_NAMES`, and sends the same `EngineEvent`s the engine would,
//! so the whole interface can be clicked through without the desktop app.
//!
//! Debug triggers, from the browser console:
//! `__ferrofetchMock.prompt("file_exists" | "archive_password" | "plugin")`,
//! `__ferrofetchMock.notice("finished" | "failed" | "all" | "warning")`.

mod fixtures;
mod model;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use ferrofetch_shared::EngineEvent;
use leptos::prelude::{set_interval_with_handle, set_timeout};
use serde_json::Value;
use wasm_bindgen::prelude::*;

use super::{check_command, Backend};
use model::Model;

/// How often the engine reports progress; the mock matches it.
const TICK: Duration = Duration::from_millis(250);
/// URL parameter that replaces the fixture with a generated list of this many links.
const LINKS_PARAM: &str = "links";
/// Name of the console object holding the debug triggers.
const DEBUG_GLOBAL: &str = "__ferrofetchMock";

type Listener = Box<dyn Fn(EngineEvent)>;

struct Inner {
    model: RefCell<Model>,
    listeners: RefCell<Vec<Listener>>,
}

impl Inner {
    /// Events reach the page after the command's answer, as they do from the shell.
    fn emit(self: &Rc<Self>, events: Vec<EngineEvent>) {
        if events.is_empty() {
            return;
        }
        let inner = Rc::clone(self);
        set_timeout(
            move || {
                for event in events {
                    for listener in inner.listeners.borrow().iter() {
                        listener(event.clone());
                    }
                }
            },
            Duration::ZERO,
        );
    }
}

pub struct MockBackend {
    inner: Rc<Inner>,
}

/// Builds the mock, starts its progress clock and installs the debug triggers.
pub fn create() -> Rc<dyn Backend> {
    let model = match requested_link_count() {
        Some(count) => fixtures::generated(count),
        None => fixtures::standard(),
    };
    let inner = Rc::new(Inner {
        model: RefCell::new(model),
        listeners: RefCell::new(Vec::new()),
    });

    let ticker = Rc::clone(&inner);
    // The mock lives as long as the page, so the clock is never stopped.
    let _ = set_interval_with_handle(
        move || {
            let events = ticker.model.borrow_mut().tick(TICK);
            ticker.emit(events);
        },
        TICK,
    );
    install_debug_triggers(&inner);
    Rc::new(MockBackend { inner })
}

#[async_trait(?Send)]
impl Backend for MockBackend {
    async fn call(&self, cmd: &'static str, args: Value) -> Result<Value, String> {
        check_command(cmd);
        let (result, events) = self.inner.model.borrow_mut().handle(cmd, &args)?;
        self.inner.emit(events);
        Ok(result)
    }

    fn on_event(&self, f: Box<dyn Fn(EngineEvent)>) {
        self.inner.listeners.borrow_mut().push(f);
    }
}

fn requested_link_count() -> Option<usize> {
    let search = web_sys::window()?.location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    params.get(LINKS_PARAM)?.parse().ok()
}

fn install_debug_triggers(inner: &Rc<Inner>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let triggers = js_sys::Object::new();

    let for_prompt = Rc::clone(inner);
    let prompt = Closure::<dyn Fn(String)>::new(move |kind: String| {
        let events = for_prompt.model.borrow_mut().open_prompt(&kind);
        for_prompt.emit(events);
    });
    let for_notice = Rc::clone(inner);
    let notice = Closure::<dyn Fn(String)>::new(move |kind: String| {
        let events = model::debug_notice(&kind);
        for_notice.emit(events);
    });

    let _ = js_sys::Reflect::set(&triggers, &"prompt".into(), prompt.as_ref());
    let _ = js_sys::Reflect::set(&triggers, &"notice".into(), notice.as_ref());
    let _ = js_sys::Reflect::set(&window, &DEBUG_GLOBAL.into(), &triggers);
    // Owned by the page from here on, like the mock itself.
    prompt.forget();
    notice.forget();
}
