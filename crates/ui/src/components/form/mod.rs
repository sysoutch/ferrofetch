//! The settings pages' controls and the helpers that tie a control to a setting. Every
//! change goes through the settings store's `change` (never `update_settings` here): a
//! toggle, a choice or a list change saves at once; a typed value saves when it is
//! committed (`field::TypedField`) and only when it is valid.

pub mod choices;
pub mod field;
pub mod reorder;
pub mod rule_editor;
pub mod rule_test;

use std::sync::Arc;

use ferrofetch_shared::view::amounts::{parse_whole, AmountProblem};
use ferrofetch_shared::{
    check_setting, key_value, path_style, set_key, PathStyle, SettingProblem, Settings,
};
use leptos::prelude::*;
use serde_json::Value;

use crate::i18n::{t, Key};
use crate::state::stores;

/// Why a typed value was not saved; shown under its field in the current language.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldError {
    /// The settings' own rule refused it (`check_setting`).
    Problem(SettingProblem),
    /// Not a whole number.
    NotANumber,
    /// Not a number (decimals allowed).
    NotAnAmount,
    /// A number with the wrong decimal mark for the language ("1.5" in German).
    DecimalSeparator,
    /// A speed below the smallest limit; the text names it with its unit.
    SpeedBelow(String),
    /// A speed above the largest limit.
    SpeedAbove(String),
}

impl FieldError {
    /// The reason in the current language; tracked, so it follows a language switch.
    pub fn text(&self) -> String {
        match self {
            FieldError::Problem(problem) => problem_text(problem),
            FieldError::NotANumber => t(Key::ProblemNotWhole).to_string(),
            FieldError::NotAnAmount => t(Key::ProblemNotNumber).to_string(),
            FieldError::DecimalSeparator => t(Key::ProblemDecimalSeparator).to_string(),
            FieldError::SpeedBelow(amount) => format!("{} {amount}", t(Key::ProblemAtLeast)),
            FieldError::SpeedAbove(amount) => format!("{} {amount}", t(Key::ProblemAtMost)),
        }
    }
}

/// A refused setting value in words.
pub fn problem_text(problem: &SettingProblem) -> String {
    match problem {
        SettingProblem::UnknownKey => t(Key::ProblemNoSuchSetting).to_string(),
        SettingProblem::WrongType => t(Key::ProblemWrongType).to_string(),
        SettingProblem::Below(min) => format!("{} {min}", t(Key::ProblemAtLeast)),
        SettingProblem::Above(max) => format!("{} {max}", t(Key::ProblemAtMost)),
        SettingProblem::Empty => t(Key::ProblemEmpty).to_string(),
        SettingProblem::TooLong(max) => format!("{} {max}", t(Key::ProblemTooLong)),
        SettingProblem::NotPlainText => t(Key::ProblemNotPlain).to_string(),
        SettingProblem::NotAbsolute => {
            // An example in the style of the system the engine runs on (Windows' until
            // the shell has said which that is).
            let example = path_style().unwrap_or(PathStyle::Windows).example();
            format!("{} {example}", t(Key::ProblemNotAbsolute))
        }
        SettingProblem::HasSpaces => t(Key::ProblemHasSpaces).to_string(),
        SettingProblem::NotFullFilePath => t(Key::ProblemNotFullFilePath).to_string(),
        SettingProblem::NotHostName => t(Key::ProblemNotHostName).to_string(),
        SettingProblem::NotLanguageCode => t(Key::ProblemNotLanguageCode).to_string(),
    }
}

/// What a typed field does with committed text: saves it and answers `Ok`, or answers
/// why not. Shared and thread-safe because the field also calls it while it is taken
/// down (a page left with an edit still waiting for its pause).
pub type Commit = Arc<dyn Fn(&str) -> Result<(), FieldError> + Send + Sync>;

/// The field's reason for an amount that was not read.
pub fn amount_error(problem: AmountProblem) -> FieldError {
    match problem {
        AmountProblem::NotANumber => FieldError::NotAnAmount,
        AmountProblem::DecimalSeparator => FieldError::DecimalSeparator,
    }
}

/// Saves `value` under `key` through the settings store, after checking it.
pub fn save_key(key: &str, value: Value) -> Result<(), FieldError> {
    check_setting(key, &value).map_err(FieldError::Problem)?;
    let key = key.to_string();
    stores().settings.change(move |s| {
        // Checked above; applied again on newer settings it stays valid.
        let _ = set_key(s, &key, value.clone());
    });
    Ok(())
}

/// The commit of a whole-number setting.
pub fn number_commit(key: &'static str) -> Commit {
    Arc::new(move |text: &str| {
        let number = parse_whole(text).ok_or(FieldError::NotANumber)?;
        save_key(key, Value::from(number))
    })
}

/// The commit of a text setting (taken as typed).
pub fn text_commit(key: &'static str) -> Commit {
    Arc::new(move |text: &str| save_key(key, Value::from(text)))
}

/// A setting's value as a field shows it: numbers and texts as they are, unset as empty.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The current value of `key` as text, tracked.
pub fn key_text(key: &'static str) -> Signal<String> {
    let settings = stores().settings;
    Signal::derive(move || {
        settings.current.with(|s| {
            key_value(s, key)
                .map(|v| value_text(&v))
                .unwrap_or_default()
        })
    })
}

/// A yes/no setting, tracked.
pub fn key_flag(read: fn(&Settings) -> bool) -> Signal<bool> {
    let settings = stores().settings;
    Signal::derive(move || settings.current.with(read))
}

/// Sets a yes/no setting at once.
pub fn flag_setter(write: fn(&mut Settings, bool)) -> Callback<bool> {
    let settings = stores().settings;
    Callback::new(move |on: bool| settings.change(move |s| write(s, on)))
}

/// Whether settings may be edited yet (the engine's settings are known), tracked.
pub fn editable() -> Signal<bool> {
    let settings = stores().settings;
    Signal::derive(move || settings.editable())
}
