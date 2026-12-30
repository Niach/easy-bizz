//! What the shell shows: plain structs with raw numbers (JSON numbers) and
//! ISO dates. The shell formats them.

use chrono::{DateTime, NaiveDate, Utc};
use einvoice::model as m;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

pub use accounting::Direction;
pub use vault::Guid as InvoiceId;

use crate::check::CheckResult;
use crate::readings::Suggested;

/// What an import was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Imported {
    /// An e-invoice, stored. It may still break rules.
    EInvoice {
        /// The new invoice.
        id: InvoiceId,
    },
    /// Readable and stored, but not an e-invoice: a plain PDF, a booking aid
    /// (ZUGFeRD MINIMUM, BASIC WL) or a file with format errors.
    NotEInvoice {
        /// The new document, waiting for the owner.
        id: InvoiceId,
        /// Why, in German.
        reason: String,
    },
    /// Nothing that can be read as an invoice. Not stored.
    Unreadable {
        /// Why, in German.
        reason: String,
    },
    /// The same file (same SHA-256) is already there.
    AlreadyThere {
        /// The invoice it is.
        id: InvoiceId,
    },
}

impl Imported {
    /// The invoice, unless nothing was stored.
    #[must_use]
    pub fn id(&self) -> Option<InvoiceId> {
        match self {
            Imported::EInvoice { id }
            | Imported::NotEInvoice { id, .. }
            | Imported::AlreadyThere { id } => Some(*id),
            Imported::Unreadable { .. } => None,
        }
    }
}

/// Where an invoice stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The owner must look: see [`InvoiceDetail::reasons`].
    Review,
    /// Filed, without a posting (nothing to book).
    Filed,
    /// Booked.
    Booked,
    /// Booked, and its month is handed to the tax adviser and locked.
    Locked,
    /// Set aside by the owner: kept, but not an invoice to handle.
    SetAside,
}

/// Invoice, credit note or cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceKind {
    /// An invoice.
    Invoice,
    /// A credit note or a cancellation: the money goes the other way.
    CreditNote,
}

impl InvoiceKind {
    pub(crate) fn of(type_code: &str) -> Self {
        match type_code {
            "381" | "396" | "532" => Self::CreditNote,
            _ => Self::Invoice,
        }
    }
}

/// An invoice in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvoiceRow {
    /// Its stable id.
    pub id: InvoiceId,
    /// Received or issued.
    pub direction: Direction,
    /// Invoice or credit note.
    pub kind: InvoiceKind,
    /// The invoice number, if known.
    pub number: Option<String>,
    /// The invoice date, if known.
    pub date: Option<NaiveDate>,
    /// Due on.
    pub due_date: Option<NaiveDate>,
    /// The other side: supplier or customer.
    pub partner: Option<String>,
    /// Total without VAT.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub net: Option<Decimal>,
    /// VAT.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub vat: Option<Decimal>,
    /// Total with VAT.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub gross: Option<Decimal>,
    /// What the invoice asks for: the total less what was paid before.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub amount_due: Option<Decimal>,
    /// ISO 4217, `EUR`.
    pub currency: Option<String>,
    /// Whether it is an e-invoice in format terms.
    pub e_invoice: bool,
    /// `XRechnung 3.0`, `ZUGFeRD EN 16931`, …; `None` for a plain PDF.
    pub format: Option<String>,
    /// Where it stands.
    pub status: Status,
    /// The invoice that cancels this one.
    pub cancelled_by: Option<InvoiceId>,
    /// The invoice this one cancels.
    pub cancels: Option<InvoiceId>,
    /// While this one waits: the invoice that seems to be the same, from the
    /// same file or with the same supplier and number.
    pub duplicate_of: Option<InvoiceId>,
    /// The day it was paid, as the owner noted or a payment shows.
    pub paid: Option<NaiveDate>,
    /// Still to be paid.
    pub open: bool,
    /// What is still to be paid, or credited, after the payments so far.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub rest: Option<Decimal>,
    /// What the reader found in a plain PDF that waits. Nothing counts it
    /// until the owner confirms it.
    pub suggested: Option<Box<Suggested>>,
    /// The file name it came with.
    pub file_name: Option<String>,
    /// When it arrived.
    pub received_at: DateTime<Utc>,
}

impl InvoiceRow {
    /// Some of it came or went over the bank account, not all.
    #[must_use]
    pub fn partly_paid(&self) -> bool {
        let less = |due: Decimal| self.rest.is_some_and(|rest| rest < due.abs());
        self.paid.is_none() && self.amount_due.is_some_and(less)
    }

    /// The day it belongs to in a list.
    pub(crate) fn day(&self) -> NaiveDate {
        let suggested = self.suggested.as_ref().and_then(|s| s.date);
        self.date
            .or(suggested)
            .unwrap_or_else(|| self.received_at.date_naive())
    }

    /// Whether there is anything to pay at all, paid by now or not.
    pub(crate) fn payable(&self) -> bool {
        self.kind == InvoiceKind::Invoice
            && self.amount_due.is_some_and(|a| a > Decimal::ZERO)
            && self.cancelled_by.is_none()
            && self.cancels.is_none()
            && self.duplicate_of.is_none()
            && self.status != Status::SetAside
    }

    /// Still open, and its due date is over. Never without a due date.
    #[must_use]
    pub fn overdue(&self, today: NaiveDate) -> bool {
        self.open && self.due_date.is_some_and(|due| due < today)
    }
}

/// Which invoices to list; the default lists all but those set aside.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    /// Only received or only issued ones.
    pub direction: Option<Direction>,
    /// Only with this status.
    pub status: Option<Status>,
    /// Only those still to be paid.
    pub open: bool,
    /// Dated on or after.
    pub from: Option<NaiveDate>,
    /// Dated on or before.
    pub to: Option<NaiveDate>,
    /// Part of the partner, the number or the file name.
    pub text: Option<String>,
}

impl Filter {
    pub(crate) fn matches(&self, r: &InvoiceRow) -> bool {
        let day = r.day();
        let none = (None, None);
        let (partner, number) = match &r.suggested {
            Some(s) => (s.supplier.as_ref(), s.number.as_ref()),
            None => none,
        };
        let text = self.text.as_deref().unwrap_or("").trim().to_lowercase();
        self.direction.is_none_or(|d| d == r.direction)
            && self
                .status
                .map_or(r.status != Status::SetAside, |s| s == r.status)
            && (!self.open || r.open)
            && self.from.is_none_or(|d| d <= day)
            && self.to.is_none_or(|d| day <= d)
            && (text.is_empty()
                || [&r.partner, &r.number, &r.file_name]
                    .into_iter()
                    .flatten()
                    .chain(partner)
                    .chain(number)
                    .any(|t| t.to_lowercase().contains(&text)))
    }
}

/// Why the owner must look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    /// In German.
    pub text: String,
    /// In two or three words, for a list.
    pub short: String,
    /// The technical message, where there is another one.
    pub original: Option<String>,
}

/// An invoice in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvoiceDetail {
    /// The list row.
    pub row: InvoiceRow,
    /// Why the owner must look; empty unless [`Status::Review`].
    pub reasons: Vec<Reason>,
    /// Format and rules.
    pub check: CheckResult,
    /// The content, if the file has readable invoice data.
    pub content: Option<Content>,
    /// The archived file.
    pub file: FileInfo,
}

/// The archived original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    /// The name to export it under.
    pub name: String,
    /// Media type.
    pub media_type: String,
    /// Bytes.
    pub size: u64,
    /// SHA-256 of the original, hex.
    pub sha256: String,
    /// The last day it must be kept.
    pub keep_until: NaiveDate,
}

/// The content of an invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    /// Who sends it.
    pub seller: PartyView,
    /// Who receives it.
    pub buyer: PartyView,
    /// The buyer's reference (Leitweg-ID).
    pub buyer_reference: Option<String>,
    /// The buyer's order number.
    pub order_reference: Option<String>,
    /// The day of delivery.
    pub delivery_date: Option<NaiveDate>,
    /// Start and end of the service period.
    pub period: Option<(Option<NaiveDate>, Option<NaiveDate>)>,
    /// Invoices it corrects or refers to.
    pub preceding: Vec<String>,
    /// Free texts.
    pub notes: Vec<String>,
    /// The lines.
    pub lines: Vec<LineView>,
    /// Discounts and charges on the whole invoice (discounts negative).
    pub adjustments: Vec<Adjustment>,
    /// VAT by rate.
    pub vat: Vec<VatView>,
    /// Already paid.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub prepaid: Option<Decimal>,
    /// Collected for someone else, on top of the invoice total.
    pub third_party: Vec<Adjustment>,
    /// Rounding of the amount to pay.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub rounding: Option<Decimal>,
    /// Still to pay.
    #[serde(with = "rust_decimal::serde::float")]
    pub amount_due: Decimal,
    /// How to pay.
    pub payment: PaymentView,
    /// The names of embedded attachments.
    pub attachments: Vec<String>,
}

/// Seller or buyer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyView {
    /// Name.
    pub name: String,
    /// Address lines: street, further lines, post code and city.
    pub address: Vec<String>,
    /// Country code.
    pub country: Option<String>,
    /// USt-IdNr.
    pub vat_id: Option<String>,
    /// Steuernummer (seller only).
    pub tax_number: Option<String>,
    /// Contact person.
    pub contact: Option<String>,
    /// Telephone.
    pub phone: Option<String>,
    /// E-mail.
    pub email: Option<String>,
}

/// An invoice line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineView {
    /// The line's id on the invoice.
    pub id: String,
    /// How deep it is below a line it is part of; 0 for the invoice's own
    /// lines. Sub-lines follow their line.
    pub depth: usize,
    /// What was sold.
    pub name: String,
    /// More about it.
    pub description: Option<String>,
    /// How many. A line that only groups others may say nothing.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub quantity: Option<Decimal>,
    /// UN/ECE unit code (`C62` piece, `HUR` hour).
    pub unit: String,
    /// Net price of one unit (of `price_base` units).
    #[serde(with = "rust_decimal::serde::float_option")]
    pub price: Option<Decimal>,
    /// The quantity the price is for, if not 1.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub price_base: Option<Decimal>,
    /// VAT rate in percent.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub vat_rate: Option<Decimal>,
    /// Net amount.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub net: Option<Decimal>,
}

/// A discount or charge on the whole invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adjustment {
    /// Why.
    pub reason: Option<String>,
    /// Net; a discount is negative.
    #[serde(with = "rust_decimal::serde::float")]
    pub amount: Decimal,
}

/// The VAT of one rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VatView {
    /// The category code (`S`, `E`, `AE`, …).
    pub category: String,
    /// Percent.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub rate: Option<Decimal>,
    /// The net amount taxed.
    #[serde(with = "rust_decimal::serde::float")]
    pub net: Decimal,
    /// The tax.
    #[serde(with = "rust_decimal::serde::float")]
    pub vat: Decimal,
    /// Why there is no VAT.
    pub exemption: Option<String>,
}

/// How to pay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentView {
    /// Terms as written.
    pub terms: Option<String>,
    /// The account to pay to.
    pub iban: Option<String>,
    /// Its BIC.
    pub bic: Option<String>,
    /// The account holder.
    pub account_name: Option<String>,
    /// What to write on the transfer.
    pub reference: Option<String>,
}

fn address(a: Option<&m::PostalAddress>) -> (Vec<String>, Option<String>) {
    let Some(a) = a else {
        return (Vec::new(), None);
    };
    let city = [&a.post_code, &a.city]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let lines = [&a.line1, &a.line2, &a.line3]
        .into_iter()
        .flatten()
        .cloned()
        .chain([city])
        .filter(|l| !l.trim().is_empty())
        .collect();
    (
        lines,
        Some(a.country_code.clone()).filter(|c| !c.is_empty()),
    )
}

fn party(
    name: &str,
    a: Option<&m::PostalAddress>,
    contact: Option<&m::Contact>,
    vat_id: Option<&String>,
    tax_number: Option<&String>,
) -> PartyView {
    let (address, country) = address(a);
    PartyView {
        name: name.to_owned(),
        address,
        country,
        vat_id: vat_id.cloned(),
        tax_number: tax_number.cloned(),
        contact: contact.and_then(|c| c.name.clone().or_else(|| c.department.clone())),
        phone: contact.and_then(|c| c.telephone.clone()),
        email: contact.and_then(|c| c.email.clone()),
    }
}

impl From<&m::Invoice> for Content {
    fn from(i: &m::Invoice) -> Self {
        let pay = i.payment_instructions.as_ref();
        let transfer = pay.and_then(|p| p.credit_transfers.first());
        let adjust = |list: &[m::AllowanceCharge], sign: Decimal| {
            list.iter()
                .map(|a| Adjustment {
                    reason: a.reason.clone(),
                    amount: a.amount * sign,
                })
                .collect::<Vec<_>>()
        };
        Content {
            seller: party(
                &i.seller.name,
                i.seller.address.as_ref(),
                i.seller.contact.as_ref(),
                i.seller.vat_identifier.as_ref(),
                i.seller.tax_registration_identifier.as_ref(),
            ),
            buyer: party(
                &i.buyer.name,
                i.buyer.address.as_ref(),
                i.buyer.contact.as_ref(),
                i.buyer.vat_identifier.as_ref(),
                None,
            ),
            buyer_reference: i.buyer_reference.clone(),
            order_reference: i.purchase_order_reference.clone(),
            delivery_date: i.delivery.as_ref().and_then(|d| d.actual_delivery_date),
            period: i.invoicing_period.as_ref().map(|p| (p.start, p.end)),
            preceding: i
                .preceding_invoices
                .iter()
                .map(|p| p.reference.clone())
                .collect(),
            notes: i
                .notes
                .iter()
                .map(|n| n.text.clone())
                .filter(|text| !text.is_empty())
                .collect(),
            lines: i
                .all_lines()
                .into_iter()
                .map(|(depth, l)| LineView {
                    id: l.id.clone(),
                    depth,
                    name: l.item.name.clone(),
                    description: l.item.description.clone(),
                    quantity: l.quantity,
                    unit: l.unit_code.clone(),
                    price: l.price.net_price,
                    price_base: l.price.base_quantity.filter(|q| *q != Decimal::ONE),
                    vat_rate: l.vat.rate,
                    net: l.net_amount,
                })
                .collect(),
            adjustments: [
                adjust(&i.allowances, Decimal::NEGATIVE_ONE),
                adjust(&i.charges, Decimal::ONE),
                i.extended
                    .logistics_charges
                    .iter()
                    .map(|c| Adjustment {
                        reason: Some(c.description.clone()).filter(|d| !d.is_empty()),
                        amount: c.amount,
                    })
                    .collect(),
            ]
            .concat(),
            vat: i
                .vat_breakdown
                .iter()
                .map(|v| VatView {
                    category: v.category_code.clone(),
                    rate: v.rate,
                    net: v.taxable_amount,
                    vat: v.tax_amount,
                    exemption: v.exemption_reason.clone(),
                })
                .collect(),
            prepaid: i.totals.prepaid_amount,
            third_party: i
                .third_party_payments
                .iter()
                .map(|p| Adjustment {
                    reason: p.description.clone().or_else(|| p.payment_type.clone()),
                    amount: p.amount,
                })
                .collect(),
            rounding: i.totals.rounding_amount,
            amount_due: i.totals.amount_due,
            payment: PaymentView {
                terms: i.payment_terms.clone(),
                iban: transfer.map(|t| t.account_identifier.clone()),
                bic: transfer.and_then(|t| t.service_provider_identifier.clone()),
                account_name: transfer.and_then(|t| t.account_name.clone()),
                reference: pay.and_then(|p| p.remittance_information.clone()),
            },
            attachments: i
                .additional_documents
                .iter()
                .filter_map(|d| d.attachment.as_ref())
                .map(|a| a.filename.clone())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(name: &str) -> Content {
        let path = format!(
            "{}/../einvoice/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let document = einvoice::read(&std::fs::read(path).expect("the file")).expect("an invoice");
        Content::from(&document.invoice)
    }

    #[test]
    fn sub_lines_follow_their_line() {
        let lines =
            content("kosit-xrechnung-testsuite/business-cases/extension/04.01a-INVOICE_ubl.xml")
                .lines;
        let shown: Vec<_> = lines.iter().map(|l| (l.depth, l.id.as_str())).collect();
        assert_eq!(
            shown[..4],
            [(0, "1"), (1, "1 1"), (2, "1 1 1"), (2, "1 1 2")]
        );
    }

    #[test]
    fn third_party_payments_add_up_to_the_amount_due() {
        let content =
            content("kosit-xrechnung-testsuite/business-cases/extension/05.01a-INVOICE_ubl.xml");
        let gross: Decimal = content.vat.iter().map(|v| v.net + v.vat).sum();
        let others: Decimal = content.third_party.iter().map(|p| p.amount).sum();
        assert_eq!(gross + others, content.amount_due);
        assert!(content.third_party.iter().all(|p| p.reason.is_some()));
    }

    #[test]
    fn shipping_costs_are_among_the_charges() {
        let content = content("easy-bizz/zugferd/extended/shipping-costs.xml");
        let shipping = content.adjustments.last().expect("a charge");
        assert_eq!(shipping.reason.as_deref(), Some("Versand"));
        assert_eq!(shipping.amount, Decimal::new(490, 2));
    }
}
