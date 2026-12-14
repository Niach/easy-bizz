use chrono::NaiveDate;

use crate::model::{Guid, SpaceId};

/// Everything the vault refuses.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A document type file does not match the schema.
    #[error("document type {id}: {message}")]
    DocType {
        /// The type id (or file name).
        id: String,
        /// What is wrong.
        message: String,
    },
    /// No such document type.
    #[error("unknown document type {0}")]
    UnknownType(String),
    /// Fields do not match their document type.
    #[error("{doc_type}.{field}: {message}")]
    Field {
        /// The document type.
        doc_type: String,
        /// The field.
        field: String,
        /// What is wrong.
        message: String,
    },
    /// No such space, or the session's ekey holds no key for it.
    #[error("no access to space {0}")]
    NoAccess(SpaceId),
    /// No such document (or not visible to this key holder).
    #[error("no document {0}")]
    NotFound(Guid),
    /// The retention period has not ended.
    #[error("document {guid} must be kept until {until}")]
    RetentionNotExpired {
        /// The document.
        guid: Guid,
        /// The last day of its retention period.
        until: NaiveDate,
    },
    /// A key could not be wrapped, unwrapped, or data could not be opened.
    #[error("crypto: {0}")]
    Crypto(String),
    /// A stored original no longer hashes to its SHA-256.
    #[error("original of {0} is corrupt (SHA-256 mismatch)")]
    Corrupt(Guid),
    /// The event log's hash chain is broken.
    #[error("event log broken at #{seq}: {message}")]
    Log {
        /// The first bad event.
        seq: u64,
        /// What is wrong.
        message: String,
    },
    /// An operation is not allowed in this state.
    #[error("{0}")]
    Invalid(String),
    /// I/O of a filesystem port.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// (De)serialising.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// The vault's result type.
pub type Result<T, E = Error> = std::result::Result<T, E>;
