use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::check::CheckResult;

/// Something wrong in what a person entered, by field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldProblem {
    /// The field, as its path in the struct (`company.vat_id`).
    pub field: String,
    /// What is wrong, in German.
    pub message: String,
}

impl FieldProblem {
    pub(crate) fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

fn list(problems: &[FieldProblem]) -> String {
    let texts: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
    texts.join(" ")
}

fn not_issued(check: &CheckResult) -> String {
    let rules = check.rule_errors().map(|f| f.text.as_str());
    let format = check.format_errors.iter().map(|f| f.text.as_str());
    let mut texts: Vec<&str> = format.chain(rules).collect();
    texts.dedup();
    texts.join(" ")
}

/// Everything the workspace refuses. The messages are German: the shell shows
/// them to the owner as they are.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The folder already holds a workspace (or parts of one).
    #[error("Im Ordner {0} liegen schon Daten von easy-bizz.")]
    Exists(PathBuf),
    /// The folder holds no workspace.
    #[error("Im Ordner {0} wurden keine Daten von easy-bizz gefunden.")]
    NotFound(PathBuf),
    /// A newer version wrote the folder.
    #[error("Die Daten stammen aus einer neueren Version von easy-bizz. Bitte aktualisieren.")]
    NewerFormat,
    /// There is no room for the copy before an update, so nothing changed.
    #[error(
        "Vor dem Update konnte easy-bizz Ihre Daten nicht sichern. Es wurde nichts verändert. Bitte freien Speicherplatz prüfen und easy-bizz erneut öffnen."
    )]
    NoCopy(Box<Error>),
    /// Another process has the workspace open.
    #[error("Die Daten sind schon geöffnet. Bitte das andere Fenster von easy-bizz schließen.")]
    InUse,
    /// This computer has no key for the workspace: ask for the recovery key.
    #[error(
        "Auf diesem Computer fehlt der Schlüssel zu den Daten. Bitte den Wiederherstellungsschlüssel eingeben."
    )]
    KeyMissing,
    /// The key does not open this workspace.
    #[error("Der Schlüssel passt nicht zu diesen Daten.")]
    WrongKey,
    /// Not a recovery key.
    #[error("Der Wiederherstellungsschlüssel ist nicht richtig geschrieben.")]
    RecoveryKey,
    /// The operating system's key store failed.
    #[error("Der Schlüsselspeicher des Computers ist nicht erreichbar: {0}")]
    KeyStore(String),
    /// Entered values are wrong.
    #[error("{}", list(.0))]
    Invalid(Vec<FieldProblem>),
    /// No such invoice.
    #[error("Die Rechnung wurde nicht gefunden.")]
    NoInvoice,
    /// The invoice was not issued: the check found errors. Nothing was
    /// archived and no number used.
    #[error("Die Rechnung wurde nicht ausgestellt. {}", not_issued(.0))]
    NotIssued(Box<CheckResult>),
    /// Anything the state of the workspace does not allow.
    #[error("{0}")]
    Refused(String),
    /// A mail did not go out.
    #[error("{text}")]
    Mail {
        /// What is wrong and what to do about it.
        text: String,
        /// The technical original.
        original: String,
    },
    /// The stored state is damaged.
    #[error("Die gespeicherten Daten sind beschädigt: {0}")]
    Damaged(String),
    /// The vault refused.
    #[error("Archiv: {0}")]
    Vault(#[from] vault::Error),
    /// The intake refused.
    #[error("Import: {0}")]
    Intake(#[from] intake::Error),
    /// Reading or writing a file.
    #[error("Datei: {0}")]
    Io(#[from] std::io::Error),
}

/// The workspace's result type.
pub type Result<T, E = Error> = std::result::Result<T, E>;
