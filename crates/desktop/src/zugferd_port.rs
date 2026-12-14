//! ZUGFeRD files for the app core, read and written by the `zugferd` crate.

use easy_bizz_app::ZugferdPort;
use einvoice::Invoice;

/// Invoice PDFs as PDF/A-3 with the invoice inside.
#[derive(Debug, Default, Clone, Copy)]
pub struct Zugferd;

impl ZugferdPort for Zugferd {
    fn extract(&self, pdf: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let found = zugferd::extract(pdf).map_err(|e| e.to_string())?;
        Ok(found.map(|f| f.xml))
    }

    fn create(&self, invoice: &Invoice) -> Result<Vec<u8>, String> {
        zugferd::create(invoice, &zugferd::Options::default()).map_err(|e| e.to_string())
    }
}
