//! Opaque identifiers handed out by the engine.

use serde::{Deserialize, Serialize};

/// Identifies one link for the lifetime of the engine database.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct LinkId(pub u64);

/// Identifies one package for the lifetime of the engine database.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct PackageId(pub u64);
