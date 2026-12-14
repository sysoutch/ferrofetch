//! Link Grabber: watching the clipboard, adding checked links straight to Downloads,
//! and how many link checks run at once.

use leptos::prelude::*;

use super::Page;
use crate::components::form::field::{InputSize, Toggle, TypedField};
use crate::components::form::{flag_setter, key_flag, key_text, number_commit};
use crate::i18n::Key;
use crate::state::SettingsPage;

#[component]
pub fn GrabberPage() -> impl IntoView {
    view! {
        <Page page=SettingsPage::Grabber>
            <Toggle
                id="grabber-clipboard"
                label=Key::ClipboardWatch
                checked=key_flag(|s| s.grabber.clipboard_watch)
                set=flag_setter(|s, on| s.grabber.clipboard_watch = on)
            />
            <Toggle
                id="grabber-auto-add"
                label=Key::SettingAutoAdd
                hint=Some(Key::SettingAutoAddHint)
                checked=key_flag(|s| s.grabber.auto_add)
                set=flag_setter(|s, on| s.grabber.auto_add = on)
            />
            <TypedField
                id="grabber-check-parallel"
                label=Key::SettingCheckParallel
                value=key_text("grabber.check_parallel")
                commit=number_commit("grabber.check_parallel")
                size=InputSize::Number
            />
            <TypedField
                id="grabber-check-per-host"
                label=Key::SettingCheckPerHost
                value=key_text("grabber.check_per_host")
                commit=number_commit("grabber.check_per_host")
                size=InputSize::Number
            />
        </Page>
    }
}
