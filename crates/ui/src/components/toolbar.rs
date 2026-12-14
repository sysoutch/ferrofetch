//! The bar across the top: run controls, adding links, clipboard watch, search, speed
//! limit and theme. Every control is wired to the engine or to a UI preference.

use ferrofetch_shared::view::{format, run_controls};
use ferrofetch_shared::Theme;
use leptos::prelude::*;

use crate::backend;
use crate::components::icon::{Icon, IconName};
use crate::components::mark::Mark;
use crate::i18n::{self, t, Key};
use crate::state::{perform, stores};

/// `aria-pressed` wants the words, not a boolean attribute.
fn pressed(on: bool) -> &'static str {
    if on {
        "true"
    } else {
        "false"
    }
}

#[component]
pub fn Toolbar() -> impl IntoView {
    view! {
        <header class="toolbar" aria-label=move || t(Key::ToolbarLabel)>
            <Mark/>
            <RunControls/>
            <span class="toolbar-divider" aria-hidden="true"></span>
            <IntakeControls/>
            <span class="toolbar-spacer"></span>
            <SearchBox/>
            <SpeedLimitToggle/>
            <ThemeToggle/>
        </header>
    }
}

#[component]
fn RunControls() -> impl IntoView {
    let run = stores().run;
    let pause_label = move || {
        if run.is_paused() {
            t(Key::Resume)
        } else {
            t(Key::Pause)
        }
    };
    view! {
        <div class="toolbar-group" role="group" aria-label=move || t(Key::RunGroupLabel)>
            <button
                type="button"
                class="tool tool-start"
                disabled=move || !run.can_start()
                aria-label=move || t(Key::Start)
                title=move || t(Key::Start)
                on:click=move |_| perform(backend::start())
            >
                <Icon name=IconName::Start/>
            </button>
            <button
                type="button"
                class="tool"
                disabled=move || !run.can_pause()
                aria-pressed=move || pressed(run.is_paused())
                aria-label=pause_label
                title=pause_label
                on:click=move |_| {
                    let paused = run_controls::pause_pressed(run.state.get_untracked());
                    perform(backend::set_paused(!paused))
                }
            >
                <Icon name=IconName::Pause/>
            </button>
            <button
                type="button"
                class="tool"
                disabled=move || !run.can_stop()
                aria-label=move || t(Key::Stop)
                title=move || t(Key::Stop)
                on:click=move |_| perform(backend::stop())
            >
                <Icon name=IconName::Stop/>
            </button>
            <button
                type="button"
                class="tool"
                disabled=move || !run.can_stop_after_current()
                aria-pressed=move || pressed(run.is_stopping_after_current())
                aria-label=move || t(Key::StopAfterCurrent)
                title=move || t(Key::StopAfterCurrent)
                on:click=move |_| {
                    let on = run_controls::stop_after_current_pressed(run.state.get_untracked());
                    perform(backend::stop_after_current(!on))
                }
            >
                <Icon name=IconName::StopAfterCurrent/>
            </button>
        </div>
    }
}

#[component]
fn IntakeControls() -> impl IntoView {
    let s = stores();
    let settings = s.settings;
    let watching = move || settings.current.with(|s| s.grabber.clipboard_watch);
    view! {
        <div class="toolbar-group">
            <button
                type="button"
                class="tool tool-labelled tool-primary"
                on:click=move |_| s.prefs.add_links_open.set(true)
            >
                <Icon name=IconName::Add/>
                <span>{move || t(Key::AddLinks)}</span>
            </button>
            <button
                type="button"
                class="tool"
                disabled=move || !settings.editable()
                aria-pressed=move || pressed(watching())
                aria-label=move || t(Key::ClipboardWatch)
                title=move || t(Key::ClipboardWatch)
                on:click=move |_| {
                    // The value is decided now: an edit may be applied again on a newer
                    // base (see `SettingsStore::change`) and must not flip twice.
                    let next = !settings.current.with_untracked(|s| s.grabber.clipboard_watch);
                    settings.change(move |s| s.grabber.clipboard_watch = next)
                }
            >
                <Icon name=IconName::Clipboard/>
            </button>
        </div>
    }
}

#[component]
fn SearchBox() -> impl IntoView {
    let search = stores().prefs.search;
    const SEARCH_ID: &str = "toolbar-search";
    view! {
        <div class="search">
            <label class="search-icon" for=SEARCH_ID>
                <Icon name=IconName::Search/>
                <span class="visually-hidden">{move || t(Key::SearchLabel)}</span>
            </label>
            <input
                id=SEARCH_ID
                class="search-input"
                type="search"
                autocomplete="off"
                spellcheck="false"
                placeholder=move || t(Key::SearchPlaceholder)
                prop:value=move || search.get()
                on:input=move |event| search.set(event_target_value(&event))
            />
        </div>
    }
}

#[component]
fn SpeedLimitToggle() -> impl IntoView {
    let settings = stores().settings;
    let on = move || settings.current.with(|s| s.general.speed_limit_enabled);
    let value = move || {
        settings
            .current
            .with(|s| s.general.speed_limit_bps)
            .map(|bps| format::speed(bps, i18n::language()))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| t(Key::SpeedLimitNotSet).to_string())
    };
    view! {
        <button
            type="button"
            class="tool tool-labelled tool-limit"
            disabled=move || !settings.editable()
            aria-pressed=move || pressed(on())
            title=move || t(Key::SpeedLimit)
            on:click=move |_| {
                let next = !settings.current.with_untracked(|s| s.general.speed_limit_enabled);
                settings.change(move |s| s.general.speed_limit_enabled = next)
            }
        >
            <Icon name=IconName::SpeedLimit/>
            <span class="visually-hidden">{move || t(Key::SpeedLimit)}</span>
            <span class="limit-value">{value}</span>
        </button>
    }
}

#[component]
fn ThemeToggle() -> impl IntoView {
    let settings = stores().settings;
    let theme = move || settings.current.with(|s| s.appearance.theme);
    let label = move || {
        let name = match theme() {
            Theme::Dark => t(Key::ThemeDark),
            Theme::Light => t(Key::ThemeLight),
            Theme::System => t(Key::ThemeSystem),
        };
        format!("{}: {name}", t(Key::Theme))
    };
    view! {
        <button
            type="button"
            class="tool"
            disabled=move || !settings.editable()
            aria-label=label
            title=label
            on:click=move |_| {
                let next = match settings.current.with_untracked(|s| s.appearance.theme) {
                    Theme::System => Theme::Light,
                    Theme::Light => Theme::Dark,
                    Theme::Dark => Theme::System,
                };
                settings.change(move |s| s.appearance.theme = next)
            }
        >
            {move || {
                let icon = match theme() {
                    Theme::Dark => IconName::ThemeDark,
                    Theme::Light => IconName::ThemeLight,
                    Theme::System => IconName::ThemeSystem,
                };
                view! { <Icon name=icon/> }
            }}
        </button>
    }
}
