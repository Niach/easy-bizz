//! Drafts, issuing and cancelling invoices.

use std::collections::BTreeSet;

use chrono::{Local, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vault::{Fields, LinkKind, LinkTarget};

use crate::check::{self, CheckResult};
use crate::drafts::{Customer, Draft, IssueFormat, cancellation};
use crate::error::{Error, FieldProblem, Result};
use crate::reading::{Container, Reading};
use crate::view::{Content, Direction, InvoiceId, InvoiceKind};
use crate::workspace::{CANCEL, ISSUE, Workspace, direction, string};

/// A draft as the invoice it would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    /// The number it would get now.
    pub number: String,
    /// Its content, with the calculated amounts.
    pub content: Content,
    /// Total without VAT.
    #[serde(with = "rust_decimal::serde::float")]
    pub net: Decimal,
    /// VAT.
    #[serde(with = "rust_decimal::serde::float")]
    pub vat: Decimal,
    /// Total with VAT.
    #[serde(with = "rust_decimal::serde::float")]
    pub gross: Decimal,
    /// What is missing before it can be issued.
    pub problems: Vec<FieldProblem>,
}

pub(crate) fn today() -> NaiveDate {
    Local::now().date_naive()
}

impl Workspace {
    /// The drafts, the last saved first.
    #[must_use]
    pub fn drafts(&self) -> &[Draft] {
        &self.desk.drafts
    }

    /// The customers of issued invoices, by name.
    #[must_use]
    pub fn customers(&self) -> &[Customer] {
        &self.desk.customers
    }

    /// Saves a draft, complete or not; a nil id makes a new one. Returns its
    /// id.
    pub fn save_draft(&mut self, mut draft: Draft) -> Result<Uuid> {
        draft.trim();
        let issued = format!("draft:{}", draft.id);
        // A draft issued meanwhile starts a new invoice.
        if draft.id.is_nil() || self.vault().find_by_source(ISSUE, &issued).is_some() {
            draft.id = Uuid::new_v4();
        }
        let id = draft.id;
        self.desk.drafts.retain(|d| d.id != id);
        self.desk.drafts.insert(0, draft);
        self.save()?;
        Ok(id)
    }

    /// Throws a draft away.
    pub fn delete_draft(&mut self, id: Uuid) -> Result<()> {
        self.desk.drafts.retain(|d| d.id != id);
        self.save()
    }

    /// The draft as the invoice it would be now.
    #[must_use]
    pub fn preview(&self, draft: &Draft) -> Preview {
        let mut draft = draft.clone();
        draft.trim();
        let number = self.next_invoice_number(draft.date).0;
        let invoice = draft.invoice(&self.settings, &number, today());
        Preview {
            number,
            net: invoice.totals.total_without_vat,
            vat: invoice.totals.vat_total.unwrap_or_default(),
            gross: invoice.totals.total_with_vat,
            content: Content::from(&invoice),
            problems: draft.problems(&self.settings),
        }
    }

    /// The full check of a draft as if it were issued now: what is missing,
    /// else every rule it breaks, at the field (`lines.1`) if the rule names
    /// one. Empty: it can be issued. Takes longer than
    /// [`Workspace::preview`], whose problems are found while typing.
    pub fn check_draft(&self, draft: &Draft) -> Result<Vec<FieldProblem>> {
        let mut draft = draft.clone();
        draft.trim();
        let invoice = match self.complete_invoice(&draft) {
            Ok((invoice, _)) => invoice,
            Err(Error::Invalid(problems)) => return Ok(problems),
            Err(e) => return Err(e),
        };
        let check = self.write(&invoice, draft.format)?.1;
        let format = check
            .format_errors
            .iter()
            .map(|f| FieldProblem::new("", &f.text));
        let rules = check.rule_errors().map(|f| {
            let line = f.position.and_then(|p| p.checked_sub(1));
            FieldProblem::new(
                line.map_or(String::new(), |i| format!("lines.{i}")),
                &f.text,
            )
        });
        Ok(format.chain(rules).collect())
    }

    /// The next number for an invoice dated `date` (today if empty), and its
    /// running number. Numbers already on issued invoices are skipped.
    fn next_invoice_number(&self, date: Option<NaiveDate>) -> (String, u32) {
        let used: BTreeSet<String> = self
            .vault()
            .documents()
            .filter(|d| direction(d) == Some(Direction::Outgoing))
            .filter_map(|d| string(&d.fields, "invoice_number"))
            .collect();
        self.desk.counters.next(
            &self.settings.invoice_number,
            date.unwrap_or_else(today),
            &used,
        )
    }

    /// The number the next invoice dated today gets.
    #[must_use]
    pub fn next_number(&self) -> String {
        self.next_invoice_number(None).0
    }

    /// Sets the next running number, for a business that numbered its
    /// invoices elsewhere before. Only upwards: numbers must not come twice.
    pub fn set_next_number(&mut self, next: u32) -> Result<()> {
        if next < self.next_invoice_number(None).1 {
            return Err(Error::Invalid(vec![FieldProblem::new(
                "next_number",
                "Die laufende Nummer kann nur erhöht werden.",
            )]));
        }
        self.desk
            .counters
            .set(&self.settings.invoice_number, today(), next);
        self.save()
    }

    /// The invoice of a draft that has everything an invoice needs.
    fn complete_invoice(&self, draft: &Draft) -> Result<(einvoice::Invoice, u32)> {
        let problems = draft.problems(&self.settings);
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        let (number, n) = self.next_invoice_number(draft.date);
        Ok((draft.invoice(&self.settings, &number, today()), n))
    }

    /// The file of an invoice and its check: what the receiver will read.
    fn write(
        &self,
        invoice: &einvoice::Invoice,
        format: IssueFormat,
    ) -> Result<(Vec<u8>, CheckResult, Container)> {
        let bytes = match format {
            IssueFormat::Zugferd => {
                let logo = self.logo()?;
                let pdf = self.zugferd.create(invoice, logo.as_deref());
                pdf.map_err(Error::Refused)?
            }
            _ => einvoice::write(invoice, format.syntax(&invoice.type_code)).into_bytes(),
        };
        let reading =
            Reading::of(&bytes, self.zugferd.as_ref()).map_err(|p| Error::Refused(p.text))?;
        // The archived file must say what the owner saw.
        if reading
            .invoice
            .as_ref()
            .is_some_and(|i| i.number != invoice.number || i.totals != invoice.totals)
        {
            return Err(Error::Refused(
                "Die geschriebene Rechnung stimmt nicht mit dem Entwurf überein.".into(),
            ));
        }
        Ok((bytes, check::check(&reading), reading.container))
    }

    /// Writes, checks and archives an invoice of ours.
    fn archive(
        &mut self,
        invoice: &einvoice::Invoice,
        format: IssueFormat,
        source_ref: String,
    ) -> Result<InvoiceId> {
        let (bytes, check, container) = self.write(invoice, format)?;
        if !check.is_e_invoice() || check.rule_errors().next().is_some() {
            return Err(Error::NotIssued(Box::new(check)));
        }
        let name: String = invoice
            .number
            .chars()
            .map(|c| if c == '/' { '-' } else { c })
            .collect();
        let ext = match container {
            Container::Pdf => "pdf",
            Container::Xml => "xml",
        };
        let outcome = self.intake.put(
            ISSUE,
            intake::Put {
                original: bytes,
                doc_type: Some("ausgangsrechnung".into()),
                fields: Fields::new(),
                source_ref,
                media_type: container.media_type().into(),
                filename: Some(format!("{name}.{ext}")),
                posting: None,
            },
        )?;
        outcome
            .guid()
            .ok_or_else(|| Error::Refused("Die Rechnung wurde nicht archiviert.".into()))
    }

    /// Issues a saved draft: gives it the next number, writes the file,
    /// checks it, archives it unchangeable and books it. The draft is gone
    /// then; a mistake is corrected with [`Workspace::cancel`].
    ///
    /// [`Error::Invalid`] while something is missing, [`Error::NotIssued`] if
    /// the check finds errors; neither uses up the number.
    pub fn issue(&mut self, draft: Uuid) -> Result<InvoiceId> {
        let source_ref = format!("draft:{draft}");
        // Issued before, but a crash kept the draft.
        if let Some(id) = self.vault().find_by_source(ISSUE, &source_ref) {
            self.delete_draft(draft)?;
            return Ok(id);
        }
        let d = self
            .desk
            .drafts
            .iter()
            .find(|d| d.id == draft)
            .cloned()
            .ok_or_else(|| Error::Refused("Der Entwurf wurde nicht gefunden.".into()))?;
        let (invoice, n) = self.complete_invoice(&d)?;
        let id = self.archive(&invoice, d.format, source_ref)?;
        self.count(invoice.issue_date, n);
        self.desk.drafts.retain(|x| x.id != draft);
        self.desk.customers.retain(|c| c.name != d.customer.name);
        self.desk.customers.push(d.customer);
        self.desk.customers.sort_by_key(|c| c.name.to_lowercase());
        self.save()?;
        Ok(id)
    }

    fn count(&mut self, date: NaiveDate, n: u32) {
        self.desk
            .counters
            .set(&self.settings.invoice_number, date, n + 1);
    }

    /// Cancels an issued invoice with a cancellation invoice
    /// (Stornorechnung) dated today, in the same format, with its own number,
    /// archived and booked like any other. This is the only way to correct an
    /// invoice. Returns the cancellation; cancelling twice returns the first.
    pub fn cancel(&mut self, id: InvoiceId) -> Result<InvoiceId> {
        if let Some(done) = self.cancelled_by(id) {
            return Ok(done);
        }
        let detail = self.invoice(id)?;
        let refuse = |text: &str| Err(Error::Refused(text.into()));
        if detail.row.direction != Direction::Outgoing {
            return refuse("Nur eigene Rechnungen können storniert werden.");
        }
        if detail.row.kind != InvoiceKind::Invoice {
            return refuse("Eine Stornorechnung oder Gutschrift kann nicht storniert werden.");
        }
        let reading = Reading::of(&self.original(id)?, self.zugferd.as_ref())
            .map_err(|p| Error::Damaged(p.original))?;
        let (Some(original), Some(detected)) = (reading.invoice, reading.detected) else {
            return refuse("Die Rechnung enthält keine lesbaren Rechnungsdaten.");
        };
        let format = match (reading.container, detected.format) {
            (Container::Pdf, _) => IssueFormat::Zugferd,
            (Container::Xml, einvoice::Format::Cii) => IssueFormat::XrechnungCii,
            (Container::Xml, _) => IssueFormat::XrechnungUbl,
        };
        let date = today().max(original.issue_date);
        let (number, n) = self.next_invoice_number(Some(date));
        let invoice = cancellation(&original, &number, date, format);
        let storno = self.archive(&invoice, format, format!("{CANCEL}{id}"))?;
        self.intake
            .vault_mut()
            .link(storno, LinkTarget::Document(id), LinkKind::Corrects)?;
        self.count(date, n);
        self.save()?;
        Ok(storno)
    }
}
