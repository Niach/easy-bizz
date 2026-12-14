//! The `zugferd` port: invoices inside PDF files.

use einvoice::Invoice;

/// Reads and writes ZUGFeRD PDFs.
pub trait ZugferdPort: Send + Sync {
    /// The invoice XML embedded in a PDF; `None` if it has none.
    fn extract(&self, pdf: &[u8]) -> Result<Option<Vec<u8>>, String>;
    /// A readable invoice PDF (PDF/A-3) with the invoice embedded as XML.
    fn create(&self, invoice: &Invoice) -> Result<Vec<u8>, String>;
}

/// No PDF support: every PDF is a PDF without invoice data, and none can be
/// written.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoZugferd;

impl ZugferdPort for NoZugferd {
    fn extract(&self, _: &[u8]) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }

    fn create(&self, _: &Invoice) -> Result<Vec<u8>, String> {
        Err("ZUGFeRD-Dateien können noch nicht geschrieben werden.".into())
    }
}
