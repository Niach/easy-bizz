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
//!   ([`ZugferdPort`]).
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

mod check;
mod error;
mod keys;
mod reading;
mod reasons;
mod settings;
mod stages;
mod state;
pub mod view;
mod workspace;
mod zugferd;

pub use check::{CheckResult, FindingLevel, FormatProblem, RuleFinding, Verdict};
pub use error::{Error, FieldProblem, Result};
pub use keys::{FixedKeyStore, KeyStore, MasterKey, OsKeyStore};
pub use settings::{Company, Datev, Settings};
pub use view::{
    Direction, Filter, Imported, InvoiceDetail, InvoiceId, InvoiceKind, InvoiceRow, Reason, Status,
};
pub use workspace::{Workspace, warm_up};
pub use zugferd::{NoZugferd, ZugferdPort};
