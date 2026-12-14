/// Everything intake refuses.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A manifest does not match the contract.
    #[error("extension {id}: {message}")]
    Manifest {
        /// The extension id.
        id: String,
        /// What is wrong.
        message: String,
    },
    /// No such extension is installed.
    #[error("no extension {0}")]
    UnknownExtension(String),
    /// The extension may not do this (a type it does not produce, a slot it
    /// did not declare).
    #[error("extension {id}: {message}")]
    NotAllowed {
        /// The extension id.
        id: String,
        /// What it tried.
        message: String,
    },
    /// The vault has no business space to receive documents.
    #[error("the vault has no business space")]
    NoBusinessSpace,
    /// The vault refused.
    #[error(transparent)]
    Vault(#[from] vault::Error),
    /// The posting hand-off failed.
    #[error("posting proposal: {0}")]
    Posting(String),
    /// I/O.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Intake's result type.
pub type Result<T, E = Error> = std::result::Result<T, E>;
