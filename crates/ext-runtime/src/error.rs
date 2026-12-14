//! Errors a script sees (host errors) and how a run fails.

use serde::{Deserialize, Serialize};

/// The kind of a host or helper error, as the script sees it (`e.kind`).
/// The names are `host-api.json`'s `errors.kinds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The manifest does not declare it.
    PermissionDenied,
    /// A parameter is missing or wrong.
    InvalidArgument,
    /// No such file or entry.
    NotFound,
    /// A declared credential slot has no secret yet.
    MissingCredential,
    /// A declared folder slot is not bound yet.
    MissingFolder,
    /// A declared mailbox slot is not granted yet.
    MissingMailbox,
    /// The request failed before a status arrived.
    Http,
    /// The mail server could not be read: connection, TLS, login, folder.
    Imap,
    /// Larger than the host allows.
    TooLarge,
    /// A helper could not read its input.
    Parse,
    /// The host failed.
    Host,
}

impl ErrorKind {
    /// Every kind.
    pub const ALL: &[ErrorKind] = &[
        ErrorKind::PermissionDenied,
        ErrorKind::InvalidArgument,
        ErrorKind::NotFound,
        ErrorKind::MissingCredential,
        ErrorKind::MissingFolder,
        ErrorKind::MissingMailbox,
        ErrorKind::Http,
        ErrorKind::Imap,
        ErrorKind::TooLarge,
        ErrorKind::Parse,
        ErrorKind::Host,
    ];

    /// The name the script sees.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::PermissionDenied => "permission_denied",
            ErrorKind::InvalidArgument => "invalid_argument",
            ErrorKind::NotFound => "not_found",
            ErrorKind::MissingCredential => "missing_credential",
            ErrorKind::MissingFolder => "missing_folder",
            ErrorKind::MissingMailbox => "missing_mailbox",
            ErrorKind::Http => "http",
            ErrorKind::Imap => "imap",
            ErrorKind::TooLarge => "too_large",
            ErrorKind::Parse => "parse",
            ErrorKind::Host => "host",
        }
    }

    /// The kind of a name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.name() == name)
    }
}

/// An error thrown into the script as `#{kind, message}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostError {
    /// What kind.
    pub kind: ErrorKind,
    /// For the person reading the log.
    pub message: String,
}

impl HostError {
    /// A new error.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// `invalid_argument`.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidArgument, message)
    }

    /// `parse`.
    pub fn parse(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Parse, message)
    }

    /// `permission_denied`.
    pub fn denied(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::PermissionDenied, message)
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind.name(), self.message)
    }
}

impl std::error::Error for HostError {}

/// How a run failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The script does not compile, or defines no `fn run(ctx)`.
    Compile,
    /// The script threw, or a host error was not caught.
    Script,
    /// A limit ended it (`limit` says which).
    Limit,
    /// The worker process died (or the host killed it to simulate a crash).
    Crashed,
    /// The worker spoke something other than the protocol.
    Protocol,
}

/// A failed run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// How.
    pub kind: FailureKind,
    /// The limit: `operations`, `call_depth`, `expr_depth`, `data_size`,
    /// `timeout`, `memory`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<String>,
    /// The uncaught host error's kind, if that is what ended it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorKind>,
    /// For the person (or agent) reading the report.
    pub message: String,
}

impl Failure {
    /// A failure without limit or error kind.
    pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            limit: None,
            error: None,
            message: message.into(),
        }
    }

    /// A limit failure.
    pub fn limit(limit: &str, message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::Limit,
            limit: Some(limit.into()),
            error: None,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.limit, self.error) {
            (Some(l), _) => write!(f, "limit {l}: {}", self.message),
            (None, Some(k)) => write!(f, "{}: {}", k.name(), self.message),
            _ => write!(f, "{}", self.message),
        }
    }
}
