//! General: where downloads go, how many run at once, the speed limit, what happens
//! when a file exists, at launch and when everything is done.

use std::sync::Arc;

use ferrofetch_shared::view::amounts::{amount_text, fitting_unit, parse_amount, ByteUnit};
use ferrofetch_shared::view::format;
use ferrofetch_shared::{check_setting, SettingProblem};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use super::Page;
use crate::backend;
use crate::components::form::choices::{file_exists_options, on_finish_options};
use crate::components::form::field::{InputSize, Row, Select, Toggle, TypedField, TypedInput};
use crate::components::form::{
    amount_error, editable, flag_setter, key_flag, key_text, number_commit, save_key, text_commit,
    Commit, FieldError,
};
use crate::i18n::{self, t, Key};
use crate::state::{notices, stores, SettingsPage};

const SPEED_KEY: &str = "general.speed_limit_bps";
const FOLDER_KEY: &str = "general.download_dir";

/// A speed in words with its unit, as the toolbar shows it.
fn speed_words(bps: u64) -> String {
    format::speed(bps, i18n::language())
}

#[component]
pub fn GeneralPage() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    // The folder picker answers when the user has chosen; nothing waits on it.
    let pick = move |_| {
        spawn_local(async move {
            match backend::pick_folder().await {
                Ok(Some(path)) => {
                    if let Err(problem) = save_key(FOLDER_KEY, Value::from(path)) {
                        notices::action_failed(problem.text());
                    }
                }
                Ok(None) => {}
                Err(error) => notices::action_failed(error),
            }
        })
    };
    let file_exists = Signal::derive(move || settings.current.with(|s| s.general.file_exists));
    let on_finish = Signal::derive(move || settings.current.with(|s| s.general.on_finish));
    view! {
        <Page page=SettingsPage::General>
            <TypedField
                id="general-folder"
                label=Key::SettingDownloadFolder
                value=key_text(FOLDER_KEY)
                commit=text_commit(FOLDER_KEY)
            >
                <button
                    type="button"
                    class="button"
                    disabled=move || !editable.get()
                    on:click=pick
                >
                    {move || t(Key::PropChooseFolder)}
                </button>
            </TypedField>
            <TypedField
                id="general-max-downloads"
                label=Key::SettingMaxDownloads
                value=key_text("general.max_downloads")
                commit=number_commit("general.max_downloads")
                size=InputSize::Number
            />
            <TypedField
                id="general-max-per-host"
                label=Key::SettingMaxPerHost
                value=key_text("general.max_per_host")
                commit=number_commit("general.max_per_host")
                size=InputSize::Number
            />
            <TypedField
                id="general-max-chunks"
                label=Key::SettingMaxChunks
                value=key_text("general.max_chunks")
                commit=number_commit("general.max_chunks")
                size=InputSize::Number
            />
            <SpeedLimit/>
            <Row id="general-file-exists" label=Key::SettingFileExists>
                <Select
                    id="general-file-exists"
                    options=file_exists_options()
                    current=file_exists
                    choose=Callback::new(move |value| settings.change(move |s| s.general.file_exists = value))
                />
            </Row>
            <Toggle
                id="general-autostart"
                label=Key::SettingAutostart
                checked=key_flag(|s| s.general.autostart_on_launch)
                set=flag_setter(|s, on| s.general.autostart_on_launch = on)
            />
            <TypedField
                id="general-retries"
                label=Key::SettingRetries
                value=key_text("general.max_retries")
                commit=number_commit("general.max_retries")
                size=InputSize::Number
                hint=Some(Key::SettingRetriesHint)
            />
            <Row id="general-on-finish" label=Key::SettingOnFinish>
                <Select
                    id="general-on-finish"
                    options=on_finish_options()
                    current=on_finish
                    choose=Callback::new(move |value| settings.change(move |s| s.general.on_finish = value))
                />
            </Row>
        </Page>
    }
}

/// The speed limit: its switch, the amount and its unit. The amount is kept when the
/// limit is switched off (`speed_limit_enabled` is separate), and an empty field means
/// no limit is set.
#[component]
fn SpeedLimit() -> impl IntoView {
    let settings = stores().settings;
    let editable = editable();
    let bps = Memo::new(move |_| settings.current.with(|s| s.general.speed_limit_bps));
    // The unit the amount is typed in; starts as the one that shows it best.
    let unit = RwSignal::new(fitting_unit(
        bps.get_untracked().unwrap_or_default(),
        &ByteUnit::SPEEDS,
    ));
    let shown = Signal::derive(move || {
        bps.get()
            .map(|b| amount_text(b, unit.get(), i18n::language()))
            .unwrap_or_default()
    });
    let commit: Commit = Arc::new(move |text: &str| {
        if text.trim().is_empty() {
            return save_key(SPEED_KEY, Value::Null);
        }
        let bytes =
            parse_amount(text, unit.get_untracked(), i18n::language()).map_err(amount_error)?;
        match check_setting(SPEED_KEY, &Value::from(bytes)) {
            Err(SettingProblem::Below(min)) => Err(FieldError::SpeedBelow(speed_words(min))),
            Err(SettingProblem::Above(max)) => Err(FieldError::SpeedAbove(speed_words(max))),
            Err(problem) => Err(FieldError::Problem(problem)),
            Ok(()) => save_key(SPEED_KEY, Value::from(bytes)),
        }
    });
    // A new unit keeps the number and changes what it means ("500 KB/s" to "500 MB/s").
    let choose_unit = {
        let commit = commit.clone();
        Callback::new(move |next: ByteUnit| {
            let typed = shown.get_untracked();
            unit.set(next);
            if !typed.is_empty() {
                if let Err(problem) = commit(&typed) {
                    notices::action_failed(problem.text());
                }
            }
        })
    };
    let units: Vec<(ByteUnit, Key)> = vec![
        (ByteUnit::Kilo, Key::UnitKbPerSecond),
        (ByteUnit::Mega, Key::UnitMbPerSecond),
    ];
    view! {
        <Toggle
            id="general-speed-on"
            label=Key::SettingSpeedLimitOn
            checked=key_flag(|s| s.general.speed_limit_enabled)
            set=flag_setter(|s, on| s.general.speed_limit_enabled = on)
        />
        <Row id="general-speed" label=Key::SpeedLimit hint=Some(Key::SettingSpeedLimitHint)>
            <TypedInput
                id="general-speed"
                value=shown
                commit=commit
                size=InputSize::Number
                placeholder=Some(Key::NoLimit)
                described_by_hint=true
            />
            <Select
                id="general-speed-unit"
                options=units
                current=unit
                choose=choose_unit
                label=Some(Key::Unit)
            />
            <span class="setting-aside" class:is-off=move || !editable.get()>
                {move || {
                    let on = settings.current.with(|s| s.general.speed_limit_enabled);
                    t(if on { Key::SpeedLimitIsOn } else { Key::SpeedLimitIsOff })
                }}
            </span>
        </Row>
    }
}
