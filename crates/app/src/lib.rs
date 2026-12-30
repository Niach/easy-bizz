//! The core of the desktop app, without any user interface: a persistent
//! [`Workspace`] that joins the vault, intake, the validator, accounting and
//! the DATEV export behind plain commands.
//!
//! - Every command finishes with its result on disk; the shell holds no state
//!   of its own.
//! - Results are serde structs with raw numbers and ISO dates ([`view`]); the
//!   shell formats them.
//! - Texts for the owner (errors, check results, review reasons) are German
//!   sentences; the technical original is kept next to them.
//! - Ports: the workspace key ([`KeyStore`]) and invoices in PDFs
//!   ([`ZugferdPort`]). Optional extensions reach a mail server through a
//!   [`mail::MailTransport`] and run in a [`Runner`]; invoices go out by mail
//!   through an [`Outbox`].
//!
//! ```
//! use easy_bizz_app::{Filter, FixedKeyStore, Imported, Workspace};
//!
//! let dir = tempfile::tempdir().unwrap();
//! let keys = FixedKeyStore::new([1; 32]); // `OsKeyStore` in the app
//! let mut ws = Workspace::create(dir.path(), &keys)?;
//! let mut settings = ws.settings().clone();
//! settings.company.name = "Beispiel Laden".into();
//! settings.company.vat_id = "DE123456789".into();
//! ws.set_settings(settings)?;
//! let outcome = ws.import_bytes("notiz.txt", b"keine Rechnung".to_vec())?;
//! assert!(matches!(outcome, Imported::Unreadable { .. }));
//! assert!(ws.invoices(&Filter::default()).is_empty());
//! # Ok::<(), easy_bizz_app::Error>(())
//! ```

mod backup;
mod bookings;
mod check;
mod closings;
mod drafts;
mod error;
mod export;
mod extensions;
mod issue;
mod keys;
mod online;
mod payments;
mod reading;
mod readings;
mod reasons;
mod sending;
mod settings;
mod stages;
mod state;
pub mod view;
mod workspace;
mod zugferd;

pub use crate::zugferd::{BundledZugferd, ZugferdPort};
pub use accounting::{ChartId, Period, Side};
pub use bookings::{
    AccountInfo, Booking, BookingLine, Details, PostingRow, PostingState, Proposal,
};
pub use check::{CheckResult, FindingLevel, FormatProblem, RuleFinding, Verdict};
pub use closings::{Ask, ClosingGap, ClosingRow, ClosingState, Movement, Question, Takings};
pub use docread::worker::{self as reader, Reader};
pub use docread::{
    Area, Error as ReadError, Kind, Known, Other, Suggestion, Value, iban_is_valid, parse_date,
};
pub use drafts::{Customer, Draft, DraftLine, IssueFormat, TaxFree};
pub use error::{Error, FieldProblem, Result};
pub use export::{ExportRecord, Month};
pub use extensions::{
    Access, Extension, FetchJob, FetchProblem, Fetched, MAILBOX, MailAccount, Runner, TILL,
    is_till_export, mail, worker_main,
};
pub use issue::Preview;
pub use keys::{FixedKeyStore, KeyStore, MasterKey, OsKeyStore};
pub use online::{
    BankProblem, BankStep, BankVisit, Challenge, Https, Line, Login, LoginId, NoAnswer,
    OfferedAccount, OnlineBank, Picture, Proof, all_banks, search_banks,
};
pub use payments::{
    Account as BankAccount, Certainty, Match, OpenInvoice, PaidBy, Part, PaymentId, PaymentRow,
    PaymentState, StatementImport, Transaction, Why, same_name, usual_discount,
};
pub use readings::{Queue, ReadJob, Suggested};
pub use sending::{Letter, NetOutbox, Outbox, SendJob, Sent, SmtpAccount};
pub use settings::{Company, Datev, Settings};
pub use view::{
    Direction, Filter, Imported, InvoiceDetail, InvoiceId, InvoiceKind, InvoiceRow, Reason, Status,
};
pub use workspace::{Workspace, warm_up};
