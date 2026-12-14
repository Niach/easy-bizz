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
