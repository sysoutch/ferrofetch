//! Everything the engine keeps between runs: the package and link lists
//! (SQLite), the settings file (JSON) and passwords (the OS credential store).
//!
//! Synchronous on purpose: callers run it off the async runtime.

mod db;
mod lists;
mod schema;
mod secrets;
mod settings_file;

use thiserror::Error;

pub use db::{ChangeSet, Loaded, RowKind, SkippedRow, Store};
pub use schema::SCHEMA_VERSION;
pub use secrets::{
    lookup_login, proxy_key, remove_login, set_login, KeyringSecrets, MemorySecrets, SecretStore,
};
pub use settings_file::{load_settings, save_settings, LoadedSettings};

/// Messages are shown to the user, so each one names the file or key involved.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StorageError {
    #[error("Download list database problem: {0}")]
    Db(String),
    #[error("File problem: {0}")]
    Io(String),
    #[error("Credential store problem: {0}")]
    Secret(String),
    #[error(
        "The download list was written by a newer Ferrofetch (database version {found}, \
         this version understands up to {known}). Update Ferrofetch to open it."
    )]
    NewerSchema { found: u32, known: u32 },
}

pub type Result<T> = std::result::Result<T, StorageError>;
