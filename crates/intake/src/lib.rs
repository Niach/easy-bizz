//! Intake as extensions: one contract for every source of the easy-bizz vault.
//!
//! - **Manifest** ([`manifest`], `schema/extension.schema.json`): the
//!   document types an extension produces, its trigger (manual, schedule,
//!   push via the local bridge), its network origins, its credential slots
//!   (secrets live in the vault's keys port, never in the manifest) and its
//!   sandbox (Rhai by default, QuickJS as fallback, native for bundled ones).
//! - **Host API** ([`IntakeHost`]): what an extension sees, bound to its own
//!   manifest: `put`, its cursor, `may_fetch` for its origins, its
//!   credential slots, the folders and mailboxes a person granted. `put` is idempotent on `(extension, source_ref)`; the
//!   cursor is stored at once, so a re-sync resumes after the last item.
//! - **Pipeline** ([`pipeline`]), the same for every source: validate →
//!   recognise and assign the owner → the owner's inbox if unsure → hand-off
//!   to accounting ([`PostingHandoff`], implemented by the accounting
//!   crate's `handoff` module); a document accounting cannot book goes
//!   back to the inbox.
//! - **Bundled** ([`bundled`]): `upload` and `hotfolder` for e-invoices, on
//!   the einvoice codecs and the pack-de validator.
//!
//! The script runtime (the Rhai worker, the host functions) lives in the
//! `ext-runtime` crate, on top of [`IntakeHost`].

pub mod bundled;
pub mod cursor;
mod error;
mod intake;
pub mod manifest;
pub mod pipeline;

pub use error::{Error, Result};
pub use intake::{Intake, IntakeHost, PutOutcome, Run, RunReport};
pub use manifest::{MailboxGrant, Manifest};
pub use pipeline::{
    Handoff, Pipeline, PostingHandoff, PostingRequest, Put, Recognise, Recognition, Validate,
    Validation,
};
