//! The intake stages of the workspace: the bundled e-invoice stages, also for
//! invoices inside PDFs, and other readable files kept for the owner's inbox
//! instead of refused (a received invoice must be archived either way).

use std::sync::Arc;

use einvoice_validate::{Level, Verdict};
use intake::bundled::{EInvoiceRecogniser, validator};
use intake::{
    Handoff, Pipeline, PostingHandoff, PostingRequest, Put, Recognise, Recognition, Validate,
    Validation,
};
use vault::{Fields, Vault};

use crate::reading::Reading;
use crate::reasons;
use crate::workspace::{number_key, string};
use crate::zugferd::ZugferdPort;

fn is_invoice(put: &Put) -> bool {
    matches!(
        put.doc_type.as_deref(),
        None | Some("eingangsrechnung" | "ausgangsrechnung")
    )
}

struct InvoiceValidator(Arc<dyn ZugferdPort>);

impl Validate for InvoiceValidator {
    fn applies(&self, put: &Put) -> bool {
        is_invoice(put)
    }

    fn validate(&self, put: &Put) -> Validation {
        let reading = match Reading::of(&put.original, self.0.as_ref()) {
            Ok(r) => r,
            Err(p) => return Validation::Reject(p.text),
        };
        if let Some(p) = reading.problem {
            return Validation::Warn(p.text);
        }
        let report = validator().validate(reading.xml.as_deref().unwrap_or_default());
        match report.verdict {
            // A profile without rules here is still an e-invoice.
            Verdict::Valid | Verdict::NotCovered => Validation::Ok,
            Verdict::NotAnEInvoice => Validation::Warn(
                "Die Datei hat Formatfehler und gilt deshalb nicht als E-Rechnung.".into(),
            ),
            Verdict::RuleErrors => Validation::Warn(match report.rules.count(Level::Error) {
                1 => "Eine Angabe in der Rechnung verstößt gegen die Regeln.".into(),
                n => format!("{n} Angaben in der Rechnung verstoßen gegen die Regeln."),
            }),
            Verdict::Undetermined => {
                Validation::Warn("Die Prüfung konnte nicht abgeschlossen werden.".into())
            }
        }
    }
}

struct InvoiceRecogniser(Arc<dyn ZugferdPort>);

impl Recognise for InvoiceRecogniser {
    fn recognise(&self, put: &Put, vault: &Vault) -> Option<Recognition> {
        if !is_invoice(put) {
            return None;
        }
        let reading = Reading::of(&put.original, self.0.as_ref()).ok()?;
        if let (Some(xml), Some(_)) = (&reading.xml, &reading.invoice) {
            let mut r = EInvoiceRecogniser.recognise(
                &Put {
                    original: xml.clone(),
                    media_type: "application/xml".into(),
                    ..put.clone()
                },
                vault,
            )?;
            // `format` says: an e-invoice in format terms (or a booking aid).
            if !validator().validate(xml).format.ok {
                r.fields.remove("format");
            }
            r.reason = r.reason.map(|e| {
                match e.as_str() {
                    "buyer not recognised" => {
                        "Die Rechnung ist nicht auf Ihre Firma ausgestellt. Bitte den Empfänger prüfen."
                    }
                    "buyer and seller are both ours" => {
                        "Sie sind Absender und Empfänger der Rechnung."
                    }
                    "buyer and seller not recognised" => {
                        "Ihre Firma kommt auf der Rechnung nicht eindeutig vor."
                    }
                    _ => return e,
                }
                .into()
            });
            // The same invoice again in another file: never booked unasked.
            let key = number_key(&r.doc_type, &r.fields);
            if key.is_some()
                && vault
                    .documents()
                    .any(|d| number_key(&d.doc_type, &d.fields) == key)
            {
                let text = |name| string(&r.fields, name).unwrap_or_default();
                r.reason = Some(reasons::same_number(
                    &text("seller_name"),
                    &text("invoice_number"),
                ));
                r.sure = false;
            }
            return Some(r);
        }
        Some(Recognition {
            doc_type: put.doc_type.clone().unwrap_or("eingangsrechnung".into()),
            space: None,
            sure: false,
            reason: reading.problem.map(|p| p.text),
            fields: Fields::new(),
        })
    }
}

/// The pipeline of the workspace.
pub(crate) fn pipeline(zugferd: &Arc<dyn ZugferdPort>) -> Pipeline {
    Pipeline {
        validators: vec![Box::new(InvoiceValidator(zugferd.clone()))],
        recognisers: vec![Box::new(InvoiceRecogniser(zugferd.clone()))],
    }
}

/// Hands accounting the invoice XML, also when the original is a PDF or not
/// UTF-8.
pub(crate) struct Posting<P> {
    pub accounting: P,
    pub zugferd: Arc<dyn ZugferdPort>,
}

impl<P: PostingHandoff> PostingHandoff for Posting<P> {
    fn propose(&mut self, request: &PostingRequest) -> intake::Result<Handoff> {
        use vault::BookingKind::{IncomingInvoice, OutgoingInvoice};
        if matches!(request.booking, IncomingInvoice | OutgoingInvoice)
            && let Ok(Reading { xml: Some(xml), .. }) =
                Reading::of(&request.original, self.zugferd.as_ref())
        {
            return self.accounting.propose(&PostingRequest {
                original: xml,
                ..request.clone()
            });
        }
        self.accounting.propose(request)
    }
}

#[cfg(test)]
mod tests {
    use intake::bundled::HOTFOLDER;

    use super::*;
    use crate::{Filter, FixedKeyStore, InvoiceDetail, Status, Workspace};

    /// `%PDF-1.7\n` followed by the XML, or by nothing.
    struct Envelope;

    impl ZugferdPort for Envelope {
        fn extract(&self, pdf: &[u8]) -> Result<Option<Vec<u8>>, String> {
            let xml = pdf.strip_prefix(b"%PDF-1.7\n").ok_or("damaged")?;
            Ok(Some(xml.to_vec()).filter(|x| !x.is_empty()))
        }
        fn create(&self, _: &einvoice::Invoice, _: Option<&[u8]>) -> Result<Vec<u8>, String> {
            Err("not in this test".into())
        }
    }

    /// What an extension delivers that only fetches files, such as from mail.
    fn deliver(ws: &mut Workspace, source_ref: &str, original: &[u8]) -> InvoiceDetail {
        let outcome = ws.intake.put(
            HOTFOLDER,
            Put {
                original: original.to_vec(),
                doc_type: Some("eingangsrechnung".into()),
                fields: Fields::new(),
                source_ref: source_ref.into(),
                media_type: "application/pdf".into(),
                filename: Some("rechnung.pdf".into()),
                posting: None,
            },
        );
        ws.invoice(outcome.unwrap().guid().unwrap()).unwrap()
    }

    #[test]
    fn delivered_pdfs_are_read_and_the_rest_waits_visibly() {
        let dir = tempfile::tempdir().unwrap();
        let keys = FixedKeyStore::new([7; 32]);
        let mut ws = Workspace::create_with(dir.path(), &keys, Arc::new(Envelope)).unwrap();
        let mut s = ws.settings().clone();
        s.company.name = "[Buyer name]".into();
        ws.set_settings(s).unwrap();

        // A ZUGFeRD PDF is an e-invoice with its data, not "a PDF without
        // readable invoice data".
        let xml = include_bytes!(
            "../../pack-de/fixtures/kosit-testsuite/standard/01.01a-INVOICE_uncefact.xml"
        );
        let pdf = [b"%PDF-1.7\n", &xml[..]].concat();
        let d = deliver(&mut ws, "mail/1", &pdf);
        assert!(d.row.e_invoice && d.content.is_some());
        assert_eq!(d.row.number.as_deref(), Some("123456XX"));
        assert!(d.reasons[0].text.contains("neuer Lieferant"));

        // The same invoice without its PDF waits as well.
        let copy = deliver(&mut ws, "mail/6", xml);
        assert_eq!(copy.row.duplicate_of, Some(d.row.id));
        assert!(copy.reasons[0].text.contains("mit der Nummer 123456XX"));
        ws.set_aside(copy.row.id).unwrap();

        // The same file from a second mail, a plain and a damaged PDF.
        for (source_ref, bytes, part) in [
            ("mail/2", &pdf[..], "schon vorhanden"),
            ("mail/3", b"%PDF-1.7\n", "normale PDF"),
            ("mail/4", b"%PDF-1.4", "beschädigt"),
        ] {
            let d = deliver(&mut ws, source_ref, bytes);
            assert_eq!(d.row.status, Status::Review, "{source_ref}");
            assert!(d.reasons[0].text.contains(part), "{:?}", d.reasons);
        }
        assert_eq!(ws.invoices(&Filter::default()).len(), 4);

        // A copy names the first one, also when the file is no e-invoice; it
        // can be put aside, the first one stays.
        let first = deliver(&mut ws, "mail/3", b"%PDF-1.7\n").row;
        assert_eq!(first.duplicate_of, None);
        let copy = deliver(&mut ws, "mail/5", b"%PDF-1.7\n");
        assert_eq!(copy.row.duplicate_of, Some(first.id));
        assert!(copy.reasons[0].text.contains("schon vorhanden"));
        ws.set_aside(copy.row.id).unwrap();
        assert_eq!(ws.invoices(&Filter::default()).len(), 4);
        assert!(ws.postings(None).is_empty());
    }
}
