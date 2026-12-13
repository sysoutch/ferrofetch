//! Packagizer and filter rules shared by the engine and the settings UI.

use serde::{Deserialize, Serialize};

use crate::link::Priority;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum TextMatch {
    Contains(String),
    Wildcard(String),
    Regex(String),
}

/// All set conditions must hold; an empty set matches everything.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct RuleConditions {
    pub file_name: Option<TextMatch>,
    pub host: Option<TextMatch>,
    pub source_url: Option<TextMatch>,
    pub extensions: Vec<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
}

/// Every `None` leaves the link's existing value alone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct RuleActions {
    pub save_to: Option<String>,
    pub package_name: Option<String>,
    pub priority: Option<Priority>,
    pub auto_extract: Option<bool>,
    pub auto_start: Option<bool>,
    pub enabled: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct PackagizerRule {
    pub name: String,
    pub enabled: bool,
    pub when: RuleConditions,
    pub then: RuleActions,
}

/// A matching link is dropped from the grabber.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct FilterRule {
    pub name: String,
    pub enabled: bool,
    pub when: RuleConditions,
}
