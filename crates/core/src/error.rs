//! Error type shared by every core operation.
//!
//! The variants map onto the outcomes a UI has to distinguish: a busy library,
//! a stale or conflicting request, a missing record, invalid input, or a real failure.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Another job holds the library (sync, metadata refresh, a move). Retry later.
    #[error("{0}")]
    Busy(String),
    /// The request no longer matches the library (stale selection, collision, occupied path).
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    /// Another Book Manager process has this library open.
    #[error("this library is already open in another Book Manager process")]
    Locked,
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("network error: {0}")]
    Network(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn other(message: impl Into<String>) -> Self {
        Error::Other(message.into())
    }
}
