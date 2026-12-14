//! Theme, density and language from `Settings.appearance`, applied to the document at
//! once. "System" follows the Windows setting live through `prefers-color-scheme`.

use ferrofetch_shared::{Density, Language, Theme};
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::prelude::*;

use crate::i18n;

use super::SettingsStore;

const DARK_QUERY: &str = "(prefers-color-scheme: dark)";
const THEME_ATTR: &str = "data-theme";
const DENSITY_ATTR: &str = "data-density";

/// Starts following the settings and the system theme. Call under the root owner.
pub fn install(settings: SettingsStore) {
    let system_dark = RwSignal::new(false);
    watch_system_theme(system_dark);

    Effect::new(move |_| {
        let appearance = settings.current.with(|s| s.appearance);
        i18n::set_language(appearance.language);
        let dark = match appearance.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => system_dark.get(),
        };
        apply_to_document(dark, appearance.density, appearance.language);
    });
}

fn watch_system_theme(system_dark: RwSignal<bool>) {
    let Some(query) = web_sys::window().and_then(|w| w.match_media(DARK_QUERY).ok().flatten())
    else {
        return;
    };
    system_dark.set(query.matches());
    let listener = Closure::<dyn Fn(web_sys::MediaQueryListEvent)>::new(
        move |event: web_sys::MediaQueryListEvent| system_dark.set(event.matches()),
    );
    let _ = query.add_event_listener_with_callback("change", listener.as_ref().unchecked_ref());
    // The browser objects are not `Send`; the page is single-threaded, so the wrapper
    // only satisfies the cleanup's signature.
    let held = SendWrapper::new((query, listener));
    on_cleanup(move || {
        let (query, listener) = held.take();
        let _ =
            query.remove_event_listener_with_callback("change", listener.as_ref().unchecked_ref());
    });
}

fn apply_to_document(dark: bool, density: Density, language: Language) {
    let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    else {
        return;
    };
    let theme = if dark { "dark" } else { "light" };
    let density = match density {
        Density::Compact => "compact",
        Density::Comfortable => "comfortable",
    };
    let _ = root.set_attribute(THEME_ATTR, theme);
    let _ = root.set_attribute(DENSITY_ATTR, density);
    let _ = root.set_attribute("lang", i18n::lang_tag(language));
}
