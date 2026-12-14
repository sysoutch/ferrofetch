//! Downloads, Link Grabber (with how many links wait there) and Settings. Follows the
//! tabs pattern: one tab in the Tab order, arrow keys, Home and End move between them.

use ferrofetch_shared::ListKind;
use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::{stores, Tab};

pub fn tab_id(tab: Tab) -> &'static str {
    match tab {
        Tab::Downloads => "tab-downloads",
        Tab::Grabber => "tab-grabber",
        Tab::Settings => "tab-settings",
    }
}

pub fn panel_id(tab: Tab) -> &'static str {
    match tab {
        Tab::Downloads => "panel-downloads",
        Tab::Grabber => "panel-grabber",
        Tab::Settings => "panel-settings",
    }
}

fn label(tab: Tab) -> Key {
    match tab {
        Tab::Downloads => Key::TabDownloads,
        Tab::Grabber => Key::TabGrabber,
        Tab::Settings => Key::TabSettings,
    }
}

fn icon(tab: Tab) -> IconName {
    match tab {
        Tab::Downloads => IconName::Downloads,
        Tab::Grabber => IconName::Grabber,
        Tab::Settings => IconName::Settings,
    }
}

/// Selects `tab` and moves keyboard focus onto it.
fn select_and_focus(selected: RwSignal<Tab>, tab: Tab) {
    selected.set(tab);
    let element = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(tab_id(tab)));
    if let Some(element) = element {
        use wasm_bindgen::JsCast;
        if let Ok(element) = element.dyn_into::<web_sys::HtmlElement>() {
            let _ = element.focus();
        }
    }
}

#[component]
pub fn TabBar() -> impl IntoView {
    let s = stores();
    let selected = s.prefs.tab;
    let lists = s.lists;
    let grabber_links = Memo::new(move |_| lists.link_count(ListKind::Grabber));

    let on_keydown = move |event: web_sys::KeyboardEvent| {
        let tabs = Tab::ALL;
        let at = tabs
            .iter()
            .position(|tab| *tab == selected.get_untracked())
            .unwrap_or(0);
        let target = match event.key().as_str() {
            "ArrowRight" => tabs[(at + 1) % tabs.len()],
            "ArrowLeft" => tabs[(at + tabs.len() - 1) % tabs.len()],
            "Home" => tabs[0],
            "End" => tabs[tabs.len() - 1],
            _ => return,
        };
        event.prevent_default();
        select_and_focus(selected, target);
    };

    let tab_button = move |tab: Tab| {
        let is_selected = move || selected.get() == tab;
        let badge = (tab == Tab::Grabber).then(|| {
            view! {
                <Show when=move || { grabber_links.get() > 0 }>
                    <span class="count-badge">
                        {move || grabber_links.get()}
                        <span class="visually-hidden">" " {move || t(Key::GrabberBadgeLabel)}</span>
                    </span>
                </Show>
            }
        });
        view! {
            <button
                type="button"
                role="tab"
                id=tab_id(tab)
                class="tab"
                aria-selected=move || if is_selected() { "true" } else { "false" }
                aria-controls=panel_id(tab)
                tabindex=move || if is_selected() { "0" } else { "-1" }
                on:click=move |_| selected.set(tab)
            >
                <Icon name=icon(tab)/>
                <span class="tab-label">{move || t(label(tab))}</span>
                {badge}
            </button>
        }
    };

    view! {
        <nav class="tabbar">
            <div role="tablist" aria-label=move || t(Key::TabsLabel) on:keydown=on_keydown>
                {Tab::ALL.into_iter().map(tab_button).collect_view()}
            </div>
        </nav>
    }
}
