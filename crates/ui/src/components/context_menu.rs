//! A pop-up menu (the lists' context menu, the column chooser) following the menu
//! pattern: arrow keys move between entries, Enter or Space runs one, Right opens a
//! submenu and Left or Escape closes it, Escape or a click elsewhere closes the menu,
//! and focus goes back to where the menu was opened from. Entries that cannot apply
//! are shown disabled, never hidden, so the menu keeps its shape.

use std::sync::Arc;

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};

/// What an entry does. A plain shared closure, not a reactive `Callback`: a menu is
/// built and run from event handlers, where a callback would belong to whichever view
/// happened to be current and could be gone (with the menu) before it runs.
pub type Act = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub enum MenuItem {
    Action {
        label: Key,
        enabled: bool,
        run: Act,
    },
    /// A setting that is on or off (a column shown or hidden).
    Check {
        label: Key,
        checked: bool,
        enabled: bool,
        run: Act,
    },
    /// One of a set (a priority level).
    Radio {
        label: Key,
        checked: bool,
        run: Act,
    },
    Submenu {
        label: Key,
        enabled: bool,
        items: Vec<MenuItem>,
    },
    Separator,
}

impl MenuItem {
    pub fn action(label: Key, enabled: bool, run: impl Fn() + Send + Sync + 'static) -> Self {
        MenuItem::Action {
            label,
            enabled,
            run: Arc::new(run),
        }
    }

    fn enabled(&self) -> bool {
        match self {
            MenuItem::Action { enabled, .. }
            | MenuItem::Check { enabled, .. }
            | MenuItem::Submenu { enabled, .. } => *enabled,
            MenuItem::Radio { .. } => true,
            MenuItem::Separator => false,
        }
    }
}

/// An open menu: where it opens, what it holds, and how focus gets back.
#[derive(Clone)]
pub struct MenuRequest {
    /// Viewport coordinates of the menu's top left corner (moved in if it would not fit).
    pub x: f64,
    pub y: f64,
    pub label: Key,
    pub items: Vec<MenuItem>,
    /// Runs when the menu closes, before any entry runs: puts focus back.
    pub on_close: Act,
}

/// Shows `request` while it is set; closing sets it to `None`.
#[component]
pub fn ContextMenu(request: RwSignal<Option<MenuRequest>>) -> impl IntoView {
    move || {
        request.get().map(|req| {
            let close = Callback::new(move |_| {
                if let Some(open) = request.get_untracked() {
                    request.set(None);
                    (open.on_close)();
                }
            });
            view! { <MenuPanel items=req.items.clone() label=req.label at=Some((req.x, req.y)) close=close parent=None/> }
        })
    }
}

/// One level of the menu. The top level is placed at `at`; a submenu sits beside its
/// entry (CSS) and has a `parent` to give focus back to.
#[component]
fn MenuPanel(
    items: Vec<MenuItem>,
    label: Key,
    at: Option<(f64, f64)>,
    close: Callback<()>,
    parent: Option<Callback<()>>,
) -> impl IntoView {
    let panel = NodeRef::<html::Div>::new();
    let active = RwSignal::new(first_enabled(&items, 0, 1));
    let open_sub = RwSignal::new(None::<usize>);
    // Bumped to put focus back on the active entry when it did not change (a submenu
    // closed over it).
    let refocus = RwSignal::new(0u32);
    let count = items.len();
    let enabled: Vec<bool> = items.iter().map(MenuItem::enabled).collect();
    let enabled = StoredValue::new(enabled);

    // Where it opens; moved left or up so the whole menu is on screen.
    let position = RwSignal::new(at);
    Effect::new(move |_| {
        let Some(element) = panel.get() else { return };
        if let Some((x, y)) = position.get_untracked() {
            let rect = element.get_bounding_client_rect();
            let (vw, vh) = viewport();
            let x = x.min(vw - rect.width()).max(0.0);
            let y = y.min(vh - rect.height()).max(0.0);
            if (x, y) != (rect.left(), rect.top()) {
                position.set(Some((x, y)));
            }
        } else {
            // A submenu that would leave the window opens on the other side.
            let rect = element.get_bounding_client_rect();
            if rect.right() > viewport().0 {
                let _ = element.class_list().add_1("menu-flip");
            }
        }
    });

    // The active entry has focus, so screen readers follow the arrow keys.
    Effect::new(move |_| {
        refocus.track();
        let Some(index) = active.get() else { return };
        let Some(element) = panel.get() else { return };
        if let Some(item) = entry_element(&element, index) {
            let _ = item.focus();
        }
    });

    // A press anywhere outside the menus closes them (only the top level listens).
    if parent.is_none() {
        let handle = window_event_listener(ev::pointerdown, move |event| {
            let inside = event
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .is_some_and(|t| t.closest(".menu").ok().flatten().is_some());
            if !inside {
                close.run(());
            }
        });
        let resize = window_event_listener(ev::resize, move |_| close.run(()));
        on_cleanup(move || {
            handle.remove();
            resize.remove();
        });
    }

    let items = StoredValue::new(items);
    let run_item = move |index: usize| {
        let Some(item) = items.with_value(|i| i.get(index).cloned()) else {
            return;
        };
        match item {
            MenuItem::Action {
                enabled: true, run, ..
            }
            | MenuItem::Check {
                enabled: true, run, ..
            }
            | MenuItem::Radio { run, .. } => {
                close.run(());
                run();
            }
            MenuItem::Submenu { enabled: true, .. } => open_sub.set(Some(index)),
            _ => {}
        }
    };

    let on_keydown = move |event: web_sys::KeyboardEvent| {
        let current = active.get_untracked();
        let enabled = enabled.get_value();
        let step = |from: usize, dir: isize| next_enabled(&enabled, from, dir);
        let handled = match event.key().as_str() {
            "ArrowDown" => {
                active.set(step(current.unwrap_or(count.saturating_sub(1)), 1));
                true
            }
            "ArrowUp" => {
                active.set(step(current.unwrap_or(0), -1));
                true
            }
            "Home" => {
                active.set(first_enabled_in(&enabled, 0, 1));
                true
            }
            "End" => {
                active.set(first_enabled_in(&enabled, count.saturating_sub(1), -1));
                true
            }
            "Enter" | " " => {
                if let Some(index) = current {
                    run_item(index);
                }
                true
            }
            "ArrowRight" => {
                if let Some(index) = current {
                    if items.with_value(|i| {
                        matches!(i.get(index), Some(MenuItem::Submenu { enabled: true, .. }))
                    }) {
                        open_sub.set(Some(index));
                    }
                }
                true
            }
            "ArrowLeft" if parent.is_some() => {
                if let Some(back) = parent {
                    back.run(());
                }
                true
            }
            "Escape" => {
                match parent {
                    Some(back) => back.run(()),
                    None => close.run(()),
                }
                true
            }
            "Tab" => {
                close.run(());
                true
            }
            _ => false,
        };
        if handled {
            event.prevent_default();
            // Keys handled here must not also reach the list or an outer menu.
            event.stop_propagation();
        }
    };

    let style = move || {
        position
            .get()
            .map(|(x, y)| format!("left:{x}px;top:{y}px"))
            .unwrap_or_default()
    };
    let class = if parent.is_some() {
        "menu menu-sub"
    } else {
        "menu"
    };

    let entries = items
        .get_value()
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let on_hover = move |_| {
                if enabled.with_value(|e| e[index]) {
                    active.set(Some(index));
                    let is_sub = items.with_value(|i| matches!(i[index], MenuItem::Submenu { .. }));
                    open_sub.set(is_sub.then_some(index));
                }
            };
            let tabindex = "-1";
            match item {
                MenuItem::Separator => view! { <div class="menu-separator" role="separator"></div> }.into_any(),
                MenuItem::Action { label, enabled, .. } => view! {
                    <div
                        class="menu-item"
                        role="menuitem"
                        tabindex=tabindex
                        data-index=index
                        aria-disabled=(!enabled).then_some("true")
                        on:click=move |_| run_item(index)
                        on:pointermove=on_hover
                    >
                        <span class="menu-mark" aria-hidden="true"></span>
                        <span class="menu-label">{move || t(label)}</span>
                    </div>
                }
                .into_any(),
                MenuItem::Check { label, checked, enabled, .. } => view! {
                    <div
                        class="menu-item"
                        role="menuitemcheckbox"
                        tabindex=tabindex
                        data-index=index
                        aria-checked=if checked { "true" } else { "false" }
                        aria-disabled=(!enabled).then_some("true")
                        on:click=move |_| run_item(index)
                        on:pointermove=on_hover
                    >
                        <span class="menu-mark menu-check" aria-hidden="true"></span>
                        <span class="menu-label">{move || t(label)}</span>
                    </div>
                }
                .into_any(),
                MenuItem::Radio { label, checked, .. } => view! {
                    <div
                        class="menu-item"
                        role="menuitemradio"
                        tabindex=tabindex
                        data-index=index
                        aria-checked=if checked { "true" } else { "false" }
                        on:click=move |_| run_item(index)
                        on:pointermove=on_hover
                    >
                        <span class="menu-mark menu-radio" aria-hidden="true"></span>
                        <span class="menu-label">{move || t(label)}</span>
                    </div>
                }
                .into_any(),
                MenuItem::Submenu { label, enabled, items: sub } => {
                    let back = Callback::new(move |_| {
                        open_sub.set(None);
                        active.set(Some(index));
                        // Focus returns to this entry once the submenu is gone.
                        refocus.update(|n| *n = n.wrapping_add(1));
                    });
                    let sub = StoredValue::new(sub);
                    view! {
                        <div
                            class="menu-item menu-has-sub"
                            role="menuitem"
                            tabindex=tabindex
                            data-index=index
                            aria-haspopup="menu"
                            aria-expanded=move || if open_sub.get() == Some(index) { "true" } else { "false" }
                            aria-disabled=(!enabled).then_some("true")
                            on:click=move |_| run_item(index)
                            on:pointermove=on_hover
                        >
                            <span class="menu-mark" aria-hidden="true"></span>
                            <span class="menu-label">{move || t(label)}</span>
                            <span class="menu-arrow" aria-hidden="true"><Icon name=IconName::Chevron/></span>
                            <Show when=move || open_sub.get() == Some(index)>
                                <MenuPanel
                                    items=sub.get_value()
                                    label=label
                                    at=None
                                    close=close
                                    parent=Some(back)
                                />
                            </Show>
                        </div>
                    }
                    .into_any()
                }
            }
        })
        .collect_view();

    view! {
        <div
            node_ref=panel
            class=class
            role="menu"
            aria-label=move || t(label)
            style=style
            on:keydown=on_keydown
            on:contextmenu=|event: web_sys::MouseEvent| event.prevent_default()
            // A submenu sits inside its entry: its clicks and moves must not also reach
            // the entry around it.
            on:click=|event: web_sys::MouseEvent| event.stop_propagation()
            on:pointermove=|event: web_sys::PointerEvent| event.stop_propagation()
        >
            {entries}
        </div>
    }
}

/// The element of entry `index` directly in this panel (not in a submenu).
fn entry_element(panel: &web_sys::HtmlDivElement, index: usize) -> Option<web_sys::HtmlElement> {
    let children = panel.children();
    (0..children.length())
        .filter_map(|i| children.item(i))
        .find(|c| c.get_attribute("data-index").as_deref() == Some(&index.to_string()))
        .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
}

fn first_enabled(items: &[MenuItem], from: usize, dir: isize) -> Option<usize> {
    let enabled: Vec<bool> = items.iter().map(MenuItem::enabled).collect();
    first_enabled_in(&enabled, from, dir)
}

/// The first enabled entry from `from` (included) going `dir`.
fn first_enabled_in(enabled: &[bool], from: usize, dir: isize) -> Option<usize> {
    let mut at = from as isize;
    while at >= 0 && (at as usize) < enabled.len() {
        if enabled[at as usize] {
            return Some(at as usize);
        }
        at += dir;
    }
    None
}

/// The next enabled entry after `from` going `dir`, wrapping around the ends.
fn next_enabled(enabled: &[bool], from: usize, dir: isize) -> Option<usize> {
    let n = enabled.len() as isize;
    if n == 0 {
        return None;
    }
    (1..=n)
        .map(|step| (from as isize + dir * step).rem_euclid(n) as usize)
        .find(|&i| enabled[i])
}

fn viewport() -> (f64, f64) {
    let window = web_sys::window();
    let size = |v: Option<Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>>| {
        v.and_then(Result::ok)
            .and_then(|v| v.as_f64())
            .unwrap_or_default()
    };
    (
        size(window.as_ref().map(|w| w.inner_width())),
        size(window.as_ref().map(|w| w.inner_height())),
    )
}
