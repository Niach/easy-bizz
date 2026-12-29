//! The `zugferd` port: invoices inside PDF files.

use einvoice::Invoice;

/// Reads and writes ZUGFeRD PDFs.
pub trait ZugferdPort: Send + Sync {
    /// The invoice XML embedded in a PDF; `None` if it has none.
    fn extract(&self, pdf: &[u8]) -> Result<Option<Vec<u8>>, String>;
    /// A readable invoice PDF (PDF/A-3) with the invoice embedded as XML and
    /// the seller's logo (PNG or JPEG), if there is one, at its head. The one
    /// credit note (type 381) the app writes is the cancellation of a whole
    /// invoice, and the page says so.
    fn create(&self, invoice: &Invoice, logo: Option<&[u8]>) -> Result<Vec<u8>, String>;
}

/// The bundled implementation: ZUGFeRD in the profile EN 16931.
#[derive(Debug, Default, Clone, Copy)]
pub struct BundledZugferd;

impl ZugferdPort for BundledZugferd {
    fn extract(&self, pdf: &[u8]) -> Result<Option<Vec<u8>>, String> {
        match zugferd::extract(pdf) {
            Ok(embedded) => Ok(embedded.map(|e| e.xml)),
            Err(e) => Err(e.to_string()),
        }
    }

    fn create(&self, invoice: &Invoice, logo: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let options = zugferd::Options {
            logo: logo.map(<[u8]>::to_vec),
            cancellation: invoice.type_code == "381",
            ..zugferd::Options::default()
        };
        zugferd::create(invoice, &options)
            .map_err(|e| format!("Die Rechnung ließ sich nicht als PDF schreiben: {e}"))
    }
}
