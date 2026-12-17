//! In-browser stand-in for the shell: the demo data. It exists only in a development
//! build of the page (`trunk serve`, plain `trunk build`) or one built with the `demo`
//! feature, and is used there when `window.__TAURI__` is missing (the page runs in a
//! normal browser). The page built for the app has none of this (`backend::without_shell`).
//! It keeps its own model, answers
//! every command in `COMMAND_NAMES`, and sends the same `EngineEvent`s the engine would,
//! so the whole interface can be clicked through without the desktop app.
//!
//! Debug triggers, from the browser console:
//! - `__ferrofetchMock.prompt("file_exists" | "archive_password" | "plugin")` asks;
//! - `__ferrofetchMock.notice("finished" | "failed" | "all" | "warning")` notifies;
//! - `__ferrofetchMock.promptSilently(kind)` asks without the `Prompt` event (a missed
//!   event), `__ferrofetchMock.forgetPrompts()` withdraws every question without
//!   `PromptClosed`; `__ferrofetchMock.resync()` then plays the shell's resync;
//! - `__ferrofetchMock.failNextSnapshot()` makes the next `snapshot` fail once;
//! - `__ferrofetchMock.failNextSecret()` makes the next login or proxy password change
//!   fail once, as a credential store that refuses it (also a deletion after a save);
//! - `__ferrofetchMock.secretStore(false)` reports the password store as unreachable
//!   (the note on the Logins and Connections pages), `secretStore(true)` as back;
//! - `__ferrofetchMock.failNextSave()` makes the next `update_settings` fail;
//!   `__ferrofetchMock.refuseNextSaves(n)` refuses the next `n` as stale;
//!   `__ferrofetchMock.holdNextSave(ms)` answers the next one only after `ms`;
//! - `__ferrofetchMock.dump()` returns the mock's lists (both orders, each package's
//!   name, priority, folder and links, each link's state, flags and name) and what was
//!   last opened, to check from the console that a command changed the model;
//! - `__ferrofetchMock.bigPaste(n)` adds `n` new links to the Link Grabber in one
//!   paste, checked over the next ticks like any paste (for the filter counters);
//! - `__ferrofetchMock.emptyPackage()` adds an empty package to Downloads (as the
//!   engine keeps one whose links could not be loaded);
//! - `__ferrofetchMock.counters()` returns `{rowsList, rollups, recounts}` (debug builds; `null`
//!   in a release build): see `state/debug_counters.rs` for healthy numbers;
//! - `__ferrofetchMock.changeSettingsLater(ms)` changes the settings as the engine would
//!   (a learned password, revision + 1) at once but reports it only after `ms`, so a
//!   save made meanwhile is refused as stale and must be built again.
//! - `__ferrofetchMock.countdown("sleep" | "shutdown", seconds?)` starts the shell's
//!   when-finished countdown (60 seconds unless given); `countdownRan()` lists the actions
//!   that reached zero (nothing ever runs). A run that ends with every download finished
//!   starts it too when the when-finished setting is Sleep or Shutdown.
//! - `__ferrofetchMock.failNextToolGet()` makes the next `video_tool_get` ("Get yt-dlp",
//!   "Check for update") fail once, with the engine's checksum sentence;
//!   `__ferrofetchMock.settings().video` (or `dump().video`) shows the video settings.
//!
//! URL parameters: `?links=N` generates N links (`&packages=P` puts them in P
//! packages); `?fail_snapshot=1` makes the first
//! snapshot fail (the start-up error screen).

mod clipboard;
mod countdown;
mod deep_scan;
mod fixtures;
mod grabber;
mod model;
mod video_pages;
mod video_tool;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use ferrofetch_shared::{Countdown, EngineEvent, Notice};
use leptos::prelude::{set_interval_with_handle, set_timeout};
use serde_json::Value;
use wasm_bindgen::prelude::*;

use super::{check_command, Backend};
use countdown::MockCountdown;
use model::Model;

/// How often the engine reports progress; the mock matches it.
const TICK: Duration = Duration::from_millis(250);
/// URL parameter that replaces the fixture with a generated list of this many links.
const LINKS_PARAM: &str = "links";
/// With `links`: spread the links over this many packages (big packages).
const PACKAGES_PARAM: &str = "packages";
/// URL parameter that makes the first snapshot fail.
const FAIL_SNAPSHOT_PARAM: &str = "fail_snapshot";
/// Why a failed snapshot failed, as the shell would word it.
const SNAPSHOT_FAILURE: &str = "The download engine is not running (mock failure).";
/// How long the mock's `video_tool_get` takes, so its busy state can be seen.
const TOOL_GET_MS: u32 = 800;
/// Name of the console object holding the debug triggers.
const DEBUG_GLOBAL: &str = "__ferrofetchMock";

type Listener = Box<dyn Fn(EngineEvent)>;

struct Inner {
    model: RefCell<Model>,
    listeners: RefCell<Vec<Listener>>,
    resync_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    /// The next `snapshot` call fails.
    fail_snapshot: Cell<bool>,
    /// The next `update_settings` is answered (and applied) only after this many
    /// milliseconds, so a save can be seen in flight.
    hold_next_save_ms: Cell<u32>,
    countdown: Rc<MockCountdown>,
}

impl Inner {
    /// Events reach the page after the command's answer, as they do from the shell.
    fn resync(self: &Rc<Self>) {
        let inner = Rc::clone(self);
        set_timeout(
            move || {
                for listener in inner.resync_listeners.borrow().iter() {
                    listener();
                }
            },
            Duration::ZERO,
        );
    }

    fn emit(self: &Rc<Self>, events: Vec<EngineEvent>) {
        if events.is_empty() {
            return;
        }
        // As the shell does on the engine's notice: the when-finished countdown.
        if events.contains(&EngineEvent::Notice(Notice::AllFinished)) {
            let action = self.model.borrow().settings.general.on_finish;
            self.countdown.start(action, None);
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
        Some(count) => fixtures::generated(count, requested_package_count()),
        None => fixtures::standard(),
    };
    let mut model = model;
    model.resume_checks();
    let inner = Rc::new(Inner {
        model: RefCell::new(model),
        listeners: RefCell::new(Vec::new()),
        resync_listeners: RefCell::new(Vec::new()),
        fail_snapshot: Cell::new(url_param(FAIL_SNAPSHOT_PARAM).is_some()),
        hold_next_save_ms: Cell::new(0),
        countdown: Rc::new(MockCountdown::default()),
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
        match cmd {
            // The shell's own work, played by the browser.
            "copy_text" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or_default();
                return clipboard::copy_text(text).await.map(|()| Value::Null);
            }
            "cancel_on_finish" => {
                self.inner.countdown.cancel();
                return Ok(Value::Null);
            }
            _ => {}
        }
        if cmd == "snapshot" && self.inner.fail_snapshot.replace(false) {
            return Err(SNAPSHOT_FAILURE.into());
        }
        if cmd == "video_tool_get" {
            sleep(TOOL_GET_MS).await;
        }
        if cmd == "update_settings" {
            let hold = self.inner.hold_next_save_ms.replace(0);
            if hold > 0 {
                sleep(hold).await;
            }
        }
        let outcome = self.inner.model.borrow_mut().handle(cmd, &args);
        let late = std::mem::take(&mut self.inner.model.borrow_mut().events_after_error);
        self.inner.emit(late);
        let (result, events) = outcome?;
        self.inner.emit(events);
        Ok(result)
    }

    fn on_event(&self, f: Box<dyn Fn(EngineEvent)>) {
        self.inner.listeners.borrow_mut().push(f);
    }

    fn on_resync(&self, f: Box<dyn Fn()>) {
        self.inner.resync_listeners.borrow_mut().push(f);
    }

    fn on_countdown(&self, f: Box<dyn Fn(Countdown)>) {
        self.inner.countdown.listen(f);
    }
}

/// Waits `ms` milliseconds without blocking the page.
async fn sleep(ms: u32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            let _ =
                window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms as i32);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

fn requested_package_count() -> Option<usize> {
    url_param(PACKAGES_PARAM)?.parse().ok()
}

fn requested_link_count() -> Option<usize> {
    url_param(LINKS_PARAM)?.parse().ok()
}

fn url_param(name: &str) -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    web_sys::UrlSearchParams::new_with_str(&search)
        .ok()?
        .get(name)
}

/// Puts `f` on the debug object as `name`; the page owns it from then on.
fn add_trigger(triggers: &js_sys::Object, name: &str, f: Closure<dyn Fn(JsValue)>) {
    let _ = js_sys::Reflect::set(triggers, &name.into(), f.as_ref());
    f.forget();
}

fn install_debug_triggers(inner: &Rc<Inner>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let triggers = js_sys::Object::new();
    let kind_of = |value: JsValue| value.as_string().unwrap_or_default();

    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "prompt",
        Closure::new(move |kind: JsValue| {
            let events = i.model.borrow_mut().open_prompt(&kind_of(kind));
            i.emit(events);
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "promptSilently",
        Closure::new(move |kind: JsValue| {
            // The question exists, but its event is lost on the way.
            let _ = i.model.borrow_mut().open_prompt(&kind_of(kind));
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "forgetPrompts",
        Closure::new(move |_: JsValue| i.model.borrow_mut().prompts.clear()),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "resync",
        Closure::new(move |_: JsValue| i.resync()),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "changeSettingsLater",
        Closure::new(move |ms: JsValue| {
            let event = i.model.borrow_mut().learn_password();
            let delay = Duration::from_millis(ms.as_f64().unwrap_or_default() as u64);
            let late = Rc::clone(&i);
            set_timeout(move || late.emit(vec![event]), delay);
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "emptyPackage",
        Closure::new(move |_: JsValue| {
            let events = i.model.borrow_mut().add_empty_package();
            i.emit(events);
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "bigPaste",
        Closure::new(move |n: JsValue| {
            let count = n.as_f64().unwrap_or_default() as usize;
            let events = i.model.borrow_mut().big_paste(count);
            i.emit(events);
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "holdNextSave",
        Closure::new(move |ms: JsValue| {
            i.hold_next_save_ms
                .set(ms.as_f64().unwrap_or_default() as u32)
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "failNextSave",
        Closure::new(move |_: JsValue| i.model.borrow_mut().fail_next_save = true),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "refuseNextSaves",
        Closure::new(move |n: JsValue| {
            i.model.borrow_mut().refuse_saves = n.as_f64().unwrap_or_default() as u32
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "failNextSecret",
        Closure::new(move |_: JsValue| i.model.borrow_mut().fail_next_secret = true),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "secretStore",
        Closure::new(move |available: JsValue| {
            let available = available.as_bool().unwrap_or(true);
            i.model.borrow_mut().secret_store_available = available;
            i.emit(vec![EngineEvent::SecretStoreChanged { available }]);
        }),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "failNextToolGet",
        Closure::new(move |_: JsValue| i.model.borrow_mut().fail_next_tool_get = true),
    );
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "failNextSnapshot",
        Closure::new(move |_: JsValue| i.fail_snapshot.set(true)),
    );
    let countdown = Rc::clone(&inner.countdown);
    let start = Closure::<dyn Fn(JsValue, JsValue)>::new(move |kind: JsValue, seconds: JsValue| {
        let action = countdown::action_named(&kind.as_string().unwrap_or_default());
        countdown.start(action, seconds.as_f64().map(|s| s as u32));
    });
    let _ = js_sys::Reflect::set(&triggers, &"countdown".into(), start.as_ref());
    start.forget();
    let countdown = Rc::clone(&inner.countdown);
    let ran = Closure::<dyn Fn() -> JsValue>::new(move || {
        let text = serde_json::to_string(&*countdown.ran.borrow()).unwrap_or_default();
        js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
    });
    let _ = js_sys::Reflect::set(&triggers, &"countdownRan".into(), ran.as_ref());
    ran.forget();
    let i = Rc::clone(inner);
    add_trigger(
        &triggers,
        "notice",
        Closure::new(move |kind: JsValue| i.emit(model::debug_notice(&kind_of(kind)))),
    );
    // `settings()`: the mock's whole settings, to check from the console that a page
    // saved what it shows. `proxyPasswords()`: the proxy addresses with a password
    // "stored" (addresses only; the mock never keeps a password).
    let i = Rc::clone(inner);
    let whole = Closure::<dyn Fn() -> JsValue>::new(move || {
        let text = serde_json::to_string(&i.model.borrow().settings).unwrap_or_default();
        js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
    });
    let _ = js_sys::Reflect::set(&triggers, &"settings".into(), whole.as_ref());
    whole.forget();
    let i = Rc::clone(inner);
    let proxies = Closure::<dyn Fn() -> JsValue>::new(move || {
        let mut addresses: Vec<String> = i.model.borrow().proxy_passwords.iter().cloned().collect();
        addresses.sort();
        let text = serde_json::to_string(&addresses).unwrap_or_default();
        js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
    });
    let _ = js_sys::Reflect::set(&triggers, &"proxyPasswords".into(), proxies.as_ref());
    proxies.forget();
    // `settingsStats()`: what the mock's settings look like, to check saves from the console.
    let i = Rc::clone(inner);
    let stats = Closure::<dyn Fn() -> JsValue>::new(move || {
        let model = i.model.borrow();
        let text = serde_json::json!({
            "revision": model.settings.revision,
            "refusedSaves": model.refused_saves,
            "learnedPasswords": model.settings.extraction.passwords.len(),
            "theme": model.settings.appearance.theme,
            "clipboardWatch": model.settings.grabber.clipboard_watch,
        })
        .to_string();
        js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
    });
    let _ = js_sys::Reflect::set(&triggers, &"settingsStats".into(), stats.as_ref());
    stats.forget();
    let i = Rc::clone(inner);
    let dump = Closure::<dyn Fn() -> JsValue>::new(move || {
        let text = i.model.borrow().dump().to_string();
        js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
    });
    let _ = js_sys::Reflect::set(&triggers, &"dump".into(), dump.as_ref());
    dump.forget();
    let counters =
        Closure::<dyn Fn() -> JsValue>::new(|| match crate::state::debug_counters::read() {
            Some((rows_list, rollups, recounts)) => {
                let text = serde_json::json!({
                    "rowsList": rows_list,
                    "rollups": rollups,
                    "recounts": recounts,
                })
                .to_string();
                js_sys::JSON::parse(&text).unwrap_or(JsValue::NULL)
            }
            None => JsValue::NULL,
        });
    let _ = js_sys::Reflect::set(&triggers, &"counters".into(), counters.as_ref());
    counters.forget();
    let _ = js_sys::Reflect::set(&window, &DEBUG_GLOBAL.into(), &triggers);
}
