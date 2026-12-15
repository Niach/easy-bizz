//! EN 16931 e-invoices for easy-bizz: the semantic model, format detection
//! and the CII and UBL codecs.
//!
//! - [`model`]: the EN 16931-1 business terms (BT-n) and groups (BG-n).
//! - [`detect`](mod@detect): syntax (CII, UBL Invoice, UBL CreditNote) and profile
//!   (XRechnung, ZUGFeRD/Factur-X, Peppol BIS) from the specification
//!   identifier BT-24.
//! - [`cii`] and [`ubl`]: pure model ↔ XML mappings. They compute nothing
//!   and check no business rules; everything they reject is a
//!   [`FormatError`].
//!
//! Validation (EN 16931 / CIUS rules, Schematron) is not part of this crate.
//!
//! Scope: the codecs map EN 16931 terms, the XRechnung extension
//! (sub-invoice lines, third-party payments) and, in CII, the terms of
//! ZUGFeRD EXTENDED in [`extended`]. [`cii`] lists what is skipped. ZUGFeRD 1.0 is rejected. ZUGFeRD PDFs are the
//! `zugferd` crate's job.
//!
//! ```
//! let xml = br#"<rsm:CrossIndustryInvoice xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100" xmlns:ram="urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100">
//!   <rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>
//!     <ram:ID>urn:factur-x.eu:1p0:minimum</ram:ID>
//!   </ram:GuidelineSpecifiedDocumentContextParameter></rsm:ExchangedDocumentContext>
//! </rsm:CrossIndustryInvoice>"#;
//! let detected = einvoice::detect(xml).unwrap();
//! assert_eq!(detected.format, einvoice::Format::Cii);
//! assert!(!detected.is_e_invoice_under_14_ustg());
//! ```

pub mod cii;
mod codec;
pub mod detect;
mod error;
pub mod extended;
pub mod model;
pub mod ubl;
mod xml;

pub use detect::{Detected, Format, Profile, ZugferdProfile};
pub use error::FormatError;
pub use model::Invoice;

/// The e-invoice syntaxes easy-bizz reads and writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Syntax {
    /// UN/CEFACT Cross Industry Invoice (D16B), used by XRechnung-CII and
    /// ZUGFeRD/Factur-X.
    Cii,
    /// OASIS UBL 2.1 Invoice or CreditNote, used by XRechnung-UBL and Peppol
    /// BIS Billing 3.0.
    Ubl,
}

/// Detects the format and profile of an e-invoice without reading it into
/// the model.
pub fn detect(xml: &[u8]) -> Result<Detected, FormatError> {
    detect::detect_root(&xml::parse(xml)?)
}

/// A document read by [`read`]: what it is, and its content.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// Format and profile.
    pub detected: Detected,
    /// The invoice content.
    pub invoice: Invoice,
}

/// Detects the format of an e-invoice and reads it into the model.
pub fn read(xml: &[u8]) -> Result<Document, FormatError> {
    let root = xml::parse(xml)?;
    let detected = detect::detect_root(&root)?;
    let invoice = match detected.format {
        Format::Cii => cii::read_root(&root)?,
        Format::UblInvoice | Format::UblCreditNote => ubl::read_root(&root)?,
    };
    Ok(Document { detected, invoice })
}

/// Writes an invoice in `format`.
pub fn write(invoice: &Invoice, format: Format) -> String {
    match format {
        Format::Cii => cii::write(invoice),
        Format::UblInvoice => ubl::write(invoice, ubl::Root::Invoice),
        Format::UblCreditNote => ubl::write(invoice, ubl::Root::CreditNote),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntaxes_are_distinct() {
        assert_ne!(Syntax::Cii, Syntax::Ubl);
    }
}
