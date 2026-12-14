//! The one error type a transfer can end with.

use thiserror::Error;

/// `Display` is the reason shown to the user in the link row.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TransferError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("Server answered HTTP {0}")]
    Http(u16),
    #[error("Disk error: {0}")]
    Disk(String),
    #[error("The file changed on the server")]
    Changed,
    #[error("Checksum does not match")]
    Checksum,
    #[error("Cancelled")]
    Cancelled,
    #[error("Not supported: {0}")]
    Unsupported(String),
    /// The user switched a proxy on and none of the enabled ones can be used; nothing
    /// was sent without one. Already worded for the user.
    #[error("{0}")]
    Proxy(String),
    /// A host plugin's own reason, already worded for the user.
    #[error("{0}")]
    Host(String),
    /// A bug in the engine, not something the link or the network did.
    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<std::io::Error> for TransferError {
    fn from(e: std::io::Error) -> Self {
        TransferError::Disk(e.to_string())
    }
}

/// What an `Engine` call reports when it cannot do what was asked. `Display` is shown to
/// the user as is.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("{0}")]
pub struct EngineError(pub String);
