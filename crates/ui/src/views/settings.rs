//! The Settings tab. The settings pages arrive in a later task; until then it holds
//! the appearance choices, which apply at once.

use ferrofetch_shared::{Density, Language, Theme};
use leptos::prelude::*;

use crate::i18n::{t, Key};
use crate::state::stores;

#[component]
pub fn SettingsView() -> impl IntoView {
    let settings = stores().settings;
    let theme = Signal::derive(move || settings.current.with(|s| s.appearance.theme));
    let language = Signal::derive(move || settings.current.with(|s| s.appearance.language));
    let density = Signal::derive(move || settings.current.with(|s| s.appearance.density));
    // Shown only once the lists are loaded, but a settings control never edits before
    // the engine's settings are known.
    let editable = Signal::derive(move || settings.editable());
    view! {
        <section class="settings-page" aria-labelledby="settings-appearance">
            <h2 id="settings-appearance" class="section-title">
                {move || t(Key::SettingsAppearance)}
            </h2>
            <Choice
                name="theme"
                legend=Key::Theme
                options=vec![
                    (Theme::System, Key::ThemeSystem),
                    (Theme::Light, Key::ThemeLight),
                    (Theme::Dark, Key::ThemeDark),
                ]
                current=theme
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.theme = value))
                editable=editable
            />
            <Choice
                name="language"
                legend=Key::SettingsLanguage
                options=vec![(Language::En, Key::LanguageEnglish), (Language::De, Key::LanguageGerman)]
                current=language
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.language = value))
                editable=editable
            />
            <Choice
                name="density"
                legend=Key::SettingsDensity
                options=vec![
                    (Density::Comfortable, Key::DensityComfortable),
                    (Density::Compact, Key::DensityCompact),
                ]
                current=density
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.density = value))
                editable=editable
            />
        </section>
    }
}

/// One choice as a row of segments: radio buttons, so arrow keys move between them.
#[component]
fn Choice<T>(
    name: &'static str,
    legend: Key,
    options: Vec<(T, Key)>,
    current: Signal<T>,
    choose: Callback<T>,
    editable: Signal<bool>,
) -> impl IntoView
where
    T: Copy + PartialEq + Send + Sync + 'static,
{
    view! {
        <fieldset class="choice">
            <legend class="choice-legend">{move || t(legend)}</legend>
            <div class="segments">
                {options
                    .into_iter()
                    .map(|(value, label)| {
                        view! {
                            <label class="segment">
                                <input
                                    type="radio"
                                    disabled=move || !editable.get()
                                    name=name
                                    prop:checked=move || current.get() == value
                                    on:change=move |_| choose.run(value)
                                />
                                <span>{move || t(label)}</span>
                            </label>
                        }
                    })
                    .collect_view()}
            </div>
        </fieldset>
    }
}
