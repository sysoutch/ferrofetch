//! Commands the front end sends to the engine.

use serde::{Deserialize, Deserializer, Serialize};

use crate::ids::{LinkId, PackageId};
use crate::link::Priority;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Selection {
    pub packages: Vec<PackageId>,
    pub links: Vec<LinkId>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AddLinksRequest {
    /// Free text; the engine pulls the URLs out of it.
    pub text: String,
    pub save_to: Option<String>,
    pub package_name: Option<String>,
    pub archive_password: Option<String>,
    pub priority: Priority,
    pub auto_extract: Option<bool>,
    pub auto_start: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum MoveTarget {
    Top,
    Bottom,
    Up,
    Down,
    Before(PackageId),
    IntoPackage { package: PackageId, index: usize },
}

/// What the user chose for a paste (`AddLinksRequest`), kept with each of its links until
/// the link's first check and placement are done, so a paste cut off by a shutdown is
/// finished at the next start exactly as it would have been.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct IntakeChoices {
    /// Which paste the link came from; links of one paste share it.
    pub paste: u64,
    pub save_to: Option<String>,
    pub package_name: Option<String>,
    pub priority: Priority,
    pub auto_extract: Option<bool>,
    pub archive_password: Option<String>,
    pub auto_start: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum RemoveMode {
    ListOnly,
    WithFiles,
}

/// Distinguishes "leave unchanged" (absent) from "set to none" (null).
fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PackagePatch {
    pub id: PackageId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive_password: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_extract: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LinkPatch {
    pub id: LinkId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}
