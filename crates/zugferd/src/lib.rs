//! ZUGFeRD / Factur-X: invoices that are a PDF to people and an EN 16931 XML
//! to programs.
//!
//! - [`extract`](extract()) finds the embedded invoice XML of any PDF, from
//!   any producer. The input is untrusted: see [`Error`] for how damaged,
//!   encrypted and hostile files end.
//! - [`create`](create()) writes an [`einvoice::Invoice`] as PDF/A-3b: a
//!   German invoice page in the manner of DIN 5008, with the CII XML embedded
//!   in the profile EN 16931 or XRECHNUNG. Page and XML come from the same
//!   model, so they agree.
//!
//! Neither validates the invoice; that is `einvoice-validate`'s job.
//!
//! ```
//! # let invoice = einvoice::Invoice::default();
//! let pdf = zugferd::create(&invoice, &zugferd::Options::default())?;
//! let embedded = zugferd::extract(&pdf)?.expect("has the XML embedded");
//! assert_eq!(embedded.file_name, "factur-x.xml");
//! let read = einvoice::read(&embedded.xml).unwrap();
//! assert_eq!(read.invoice.number, invoice.number);
//! # Ok::<(), zugferd::Error>(())
//! ```

pub mod create;
mod error;
pub mod extract;
mod filters;
mod german;
mod layout;
mod pdf;
mod reader;
mod text;

pub use create::{Options, Profile, create, logo};
pub use error::Error;
pub use extract::{Embedded, extract};
pub use german::payment_terms;
