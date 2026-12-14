//! The codec error type.

/// Why a document could not be read into the model.
///
/// Every variant is a **format error**: the bytes are not XML, not a
/// supported e-invoice syntax, or lack structure the model cannot do
/// without (for example a line without a quantity). None of them is a
/// business rule: EN 16931 rules (BR-n, BR-CO-n, CIUS rules) are checked by
/// the validator on documents that did read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FormatError {
    /// The bytes are not well-formed UTF-8 XML.
    #[error("not well-formed XML at byte {position}: {message}")]
    NotXml {
        /// What the parser stumbled over.
        message: String,
        /// Byte offset of the problem.
        position: u64,
    },
    /// The root element is not a CII invoice, UBL Invoice or UBL CreditNote.
    #[error("unknown root element {{{namespace}}}{name}")]
    UnknownRoot {
        /// Namespace URI of the root element (empty if none).
        namespace: String,
        /// Local name of the root element.
        name: String,
    },
    /// A known but unsupported syntax, such as ZUGFeRD 1.0
    /// (`CrossIndustryDocument`).
    #[error("unsupported syntax: {0}")]
    UnsupportedSyntax(String),
    /// The document is valid XML of the other syntax than the codec that was
    /// asked to read it (for example UBL passed to the CII reader).
    #[error("expected {expected}, found {found}")]
    WrongSyntax {
        /// The syntax the codec reads.
        expected: &'static str,
        /// The syntax that was found.
        found: &'static str,
    },
    /// A mandatory element or attribute is missing.
    #[error("missing mandatory element {path}")]
    MissingElement {
        /// Path of the missing element, e.g.
        /// `ExchangedDocument/IssueDateTime/DateTimeString`.
        path: String,
    },
    /// A value cannot be parsed into its data type (decimal, date, indicator).
    #[error("invalid {expected} {value:?} at {path}")]
    InvalidValue {
        /// Path of the element or attribute.
        path: String,
        /// The offending text.
        value: String,
        /// The expected data type, e.g. `decimal` or `date (YYYYMMDD)`.
        expected: &'static str,
    },
}
