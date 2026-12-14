//! Appearance: theme, language and density, which apply at once.

use leptos::prelude::*;

use super::Page;
use crate::components::form::choices::{density_options, language_options, theme_options};
use crate::components::form::field::Choice;
use crate::i18n::Key;
use crate::state::{stores, SettingsPage};

#[component]
pub fn AppearancePage() -> impl IntoView {
    let settings = stores().settings;
    let theme = Signal::derive(move || settings.current.with(|s| s.appearance.theme));
    let language = Signal::derive(move || settings.current.with(|s| s.appearance.language));
    let density = Signal::derive(move || settings.current.with(|s| s.appearance.density));
    view! {
        <Page page=SettingsPage::Appearance>
            <Choice
                name="theme"
                legend=Key::Theme
                options=theme_options()
                current=theme
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.theme = value))
            />
            <Choice
                name="language"
                legend=Key::SettingsLanguage
                options=language_options()
                current=language
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.language = value))
            />
            <Choice
                name="density"
                legend=Key::SettingsDensity
                options=density_options()
                current=density
                choose=Callback::new(move |value| settings.change(move |s| s.appearance.density = value))
            />
        </Page>
    }
}
