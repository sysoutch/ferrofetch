//! Ferrofetch's mark (the app icon's arrow dropping into a tray), drawn in the theme's
//! colours.

use leptos::prelude::*;

use crate::i18n::{t, Key};

#[component]
pub fn Mark() -> impl IntoView {
    view! {
        <span class="mark">
            <svg class="mark-art" viewBox="0 0 1024 1024" aria-hidden="true" focusable="false">
                <rect class="mark-ground" width="1024" height="1024" rx="224"/>
                <rect class="mark-ink" x="462" y="170" width="100" height="330"/>
                <polygon class="mark-ink" points="332,460 692,460 512,660"/>
                <polyline
                    class="mark-stroke"
                    points="262,590 262,800 762,800 762,590"
                />
            </svg>
            <span class="visually-hidden">{move || t(Key::AppName)}</span>
        </span>
    }
}
