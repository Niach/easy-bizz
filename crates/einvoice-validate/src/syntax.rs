//! Recognising the syntax of a document from its root element.

use serde::{Deserialize, Serialize};

/// The UN/CEFACT CII namespace (D16B, as used by EN 16931, XRechnung and ZUGFeRD).
pub const CII_NAMESPACE: &str = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// The UBL 2.1 Invoice namespace.
pub const UBL_INVOICE_NAMESPACE: &str = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
/// The UBL 2.1 `CreditNote` namespace.
pub const UBL_CREDIT_NOTE_NAMESPACE: &str =
    "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";

/// An e-invoice syntax, as recognised from the root element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Syntax {
    /// UN/CEFACT `rsm:CrossIndustryInvoice` (D16B).
    Cii,
    /// OASIS UBL 2.1 `Invoice`.
    UblInvoice,
    /// OASIS UBL 2.1 `CreditNote`.
    UblCreditNote,
}

impl Syntax {
    /// The syntax of a root element, from its namespace and local name.
    #[must_use]
    pub fn from_root(namespace: Option<&str>, local: &str) -> Option<Self> {
        match (namespace?, local) {
            (CII_NAMESPACE, "CrossIndustryInvoice") => Some(Self::Cii),
            (UBL_INVOICE_NAMESPACE, "Invoice") => Some(Self::UblInvoice),
            (UBL_CREDIT_NOTE_NAMESPACE, "CreditNote") => Some(Self::UblCreditNote),
            _ => None,
        }
    }

    /// The family of the syntax: the schema and rule set that apply to it.
    #[must_use]
    pub const fn family(self) -> SyntaxFamily {
        match self {
            Self::Cii => SyntaxFamily::Cii,
            Self::UblInvoice | Self::UblCreditNote => SyntaxFamily::Ubl,
        }
    }

    /// `cii`, `ubl-invoice` or `ubl-credit-note`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cii => "cii",
            Self::UblInvoice => "ubl-invoice",
            Self::UblCreditNote => "ubl-credit-note",
        }
    }
}

/// A syntax family: UBL (Invoice and `CreditNote` share their schemas and rules) or
/// CII.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyntaxFamily {
    /// UN/CEFACT CII D16B.
    Cii,
    /// OASIS UBL 2.1.
    Ubl,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots() {
        assert_eq!(
            Syntax::from_root(Some(CII_NAMESPACE), "CrossIndustryInvoice"),
            Some(Syntax::Cii)
        );
        assert_eq!(
            Syntax::from_root(Some(UBL_INVOICE_NAMESPACE), "Invoice"),
            Some(Syntax::UblInvoice)
        );
        assert_eq!(
            Syntax::from_root(Some(UBL_CREDIT_NOTE_NAMESPACE), "CreditNote"),
            Some(Syntax::UblCreditNote)
        );
        assert_eq!(
            Syntax::from_root(Some(UBL_INVOICE_NAMESPACE), "CreditNote"),
            None
        );
        assert_eq!(Syntax::from_root(None, "Invoice"), None);
        assert_eq!(Syntax::UblCreditNote.family(), SyntaxFamily::Ubl);
    }
}
