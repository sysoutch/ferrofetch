//! Tray and notifications: what closing the window does, and which packages are worth a
//! Windows notification. The shell reads them live (`crates/app/src/window.rs`,
//! `notify.rs`), so a change applies without a restart.

use leptos::prelude::*;

use super::Page;
use crate::components::form::field::Toggle;
use crate::components::form::{flag_setter, key_flag};
use crate::i18n::Key;
use crate::state::SettingsPage;

#[component]
pub fn TrayPage() -> impl IntoView {
    view! {
        <Page page=SettingsPage::Tray note=Some(Key::TrayNote)>
            <Toggle
                id="tray-close"
                label=Key::SettingCloseToTray
                checked=key_flag(|s| s.tray.close_to_tray)
                set=flag_setter(|s, on| s.tray.close_to_tray = on)
            />
            <Toggle
                id="tray-finished"
                label=Key::SettingNotifyFinished
                checked=key_flag(|s| s.tray.notify_finished)
                set=flag_setter(|s, on| s.tray.notify_finished = on)
            />
            <Toggle
                id="tray-failed"
                label=Key::SettingNotifyFailed
                checked=key_flag(|s| s.tray.notify_failed)
                set=flag_setter(|s, on| s.tray.notify_failed = on)
            />
        </Page>
    }
}
