//! The crate's error type.

/// Why a PDF could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The bytes have no PDF header.
    #[error("not a PDF file")]
    NotAPdf,
    /// The PDF is encrypted (password or permissions). Nothing in it can be
    /// read without decrypting it; ZUGFeRD files are PDF/A-3, which forbids
    /// encryption.
    #[error("the PDF is encrypted")]
    Encrypted,
    /// The PDF, or the attachment holding the invoice, is damaged beyond
    /// what rebuilding the object index can repair.
    #[error("the PDF is damaged: {0}")]
    Broken(String),
    /// The invoice is stored with a stream filter this crate does not decode.
    #[error("unsupported PDF stream filter {0}")]
    UnsupportedFilter(String),
    /// Reading would take more work or memory than any real invoice needs
    /// (a decompression bomb or a file built to waste time).
    #[error("the PDF exceeds the reading limits")]
    LimitExceeded,
    /// The logo is not a readable PNG or JPEG.
    #[error("unusable logo: {0}")]
    Logo(String),
    /// The invoice has sub-lines, third-party payments or other terms that
    /// the written profiles (EN 16931, XRECHNUNG) do not allow.
    #[error("the invoice has terms outside EN 16931, which the profile does not allow")]
    ExtensionTerms,
    /// A PDF limit or the bundled fonts stood in the way of writing.
    #[error("cannot write the PDF: {0}")]
    Write(String),
}

impl Error {
    pub(crate) fn broken(what: impl Into<String>) -> Error {
        Error::Broken(what.into())
    }
}
