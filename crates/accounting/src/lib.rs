//! The easy-bizz accounting eApp: bookkeeping on top of the vault.
//!
//! It references vault documents only by their stable GUID
//! ([`Posting::source_document`], later the DATEV Beleglink), never files.
//!
//! - [`chart`]: the DATEV standard charts (SKR03 now, an SKR04 slot) with
//!   their BU tax keys, as data (`charts/skr03.json`, with its sources and
//!   what could not be verified).
//! - [`posting`]: [`Posting`], the [`Buchungsstapel`] per [`Period`], and
//!   the [`Ledger`] with its period lock (Festschreibung): no posting is
//!   ever changed, corrections are Storno postings.
//! - [`parties`]: Debitoren and Kreditoren derived from invoice parties.
//! - [`rules`], [`invoice`], [`cash`]: posting proposals by rules from
//!   e-invoices and POS closings ([`CashClosing`]); uncertain cases are
//!   [`Outcome::NeedsReview`] for the owner's inbox.
//! - [`close`]: the monthly close checklist.
//! - [`app`]: the Exponential Apps manifest (`app.json`) of the eApp.
//! - `handoff` (feature `intake`): the books behind intake's posting
//!   hand-off: e-invoices and Z-Bons are proposed and booked, Kassenbelege
//!   only linked to their closing, uncertain cases back to the inbox.
//!
//! The DATEV EXTF export builds on [`Posting`] and
//! [`Buchungsstapel`]; the table in [`posting`] maps the fields.

pub mod app;
pub mod cash;
pub mod chart;
pub mod close;
#[cfg(feature = "intake")]
pub mod handoff;
pub mod invoice;
pub mod parties;
pub mod posting;
pub mod rules;

pub use cash::{BusinessCaseTotal, CashClosing, PaymentTotal, PaymentType, VatSales};
pub use chart::{Chart, ChartId};
pub use close::{Checklist, CloseInputs, checklist};
pub use invoice::Direction;
pub use parties::{Party, PartyKey, PartyRole, PersonalAccount, PersonalAccounts};
pub use posting::{
    AccountNumber, BuKey, Buchungsstapel, Ledger, Period, Posting, PostingError, PostingId, Side,
};
pub use rules::{Outcome, PostingRules, Proposal, Review, ReviewReason};
