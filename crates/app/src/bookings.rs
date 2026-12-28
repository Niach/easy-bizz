//! Postings: what accounting proposes, what the owner confirms or corrects.
//!
//! When the rules are sure, an invoice is booked on import. When they are
//! not, it waits in review with a [`Proposal`]; [`Workspace::confirm`] books
//! it. A booked posting never changes: [`Workspace::correct`] reverses it
//! (Generalumkehr) and books anew.

use accounting::chart::TaxDirection;
use accounting::rules::{SupplierAccount, SupplierRule};
use accounting::{Chart, Ledger, Party, PartyRole, Period, Posting, PostingId, ReviewReason, Side};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use vault::{Document, FieldValue, Fields, LinkKind, LinkTarget, Money};

use crate::error::{Error, FieldProblem, Result};
use crate::reading::Reading;
use crate::view::{Direction, InvoiceId, InvoiceKind, InvoiceRow, Reason, Status};
use crate::workspace::Workspace;

/// One line of a booking: a gross amount on an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingLine {
    /// The expense or revenue account ([`Workspace::accounts`]).
    pub account: u32,
    /// The VAT in the amount, in percent.
    #[serde(with = "rust_decimal::serde::float")]
    pub vat_rate: Decimal,
    /// With VAT. Positive in the invoice's usual direction, also on a credit
    /// note.
    #[serde(with = "rust_decimal::serde::float")]
    pub gross: Decimal,
}

/// What the owner confirms.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Booking {
    /// The booking date; the invoice date if empty. Needs an open month.
    pub date: Option<NaiveDate>,
    /// The lines; they add up to the invoice total.
    pub lines: Vec<BookingLine>,
    /// Book this supplier's later invoices the same way without asking.
    pub remember: bool,
}

/// What accounting proposes for an invoice, or how it is booked now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// The invoice.
    pub invoice: InvoiceId,
    /// The booking date: the invoice date, or the first day of the next open
    /// month if that one is locked.
    pub date: NaiveDate,
    /// The lines. Empty if nothing can be proposed.
    pub lines: Vec<BookingLine>,
    /// Why the owner is asked.
    pub reasons: Vec<Reason>,
}

/// An account to choose from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    /// The number.
    pub number: u32,
    /// The name.
    pub name: String,
    /// The only VAT rate it takes (an automatic account); `None` for any.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub vat_rate: Option<Decimal>,
}

/// Where a posting stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostingState {
    /// Booked; its month is open.
    Booked,
    /// Booked and handed over; its month is locked.
    Locked,
}

/// A posting in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostingRow {
    /// Its id.
    pub id: String,
    /// The invoice (or other document) it comes from.
    pub document: InvoiceId,
    /// Booking date.
    pub date: NaiveDate,
    /// Amount in EUR, positive.
    #[serde(with = "rust_decimal::serde::float")]
    pub amount: Decimal,
    /// Soll (`S`) or Haben (`H`) of `account`.
    pub side: Side,
    /// Konto.
    pub account: u32,
    /// Its name: the customer or supplier.
    pub account_name: String,
    /// Gegenkonto.
    pub contra_account: u32,
    /// Its name.
    pub contra_name: String,
    /// BU-Schlüssel.
    pub bu_key: Option<u16>,
    /// The invoice number.
    pub document_number: String,
    /// Buchungstext.
    pub text: String,
    /// This posting reverses an earlier one.
    pub reversal: bool,
    /// A later posting reverses this one.
    pub reversed: bool,
    /// Open or locked.
    pub state: PostingState,
}

/// What a document without invoice data (a plain PDF) says, typed in by the
/// owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    /// The invoice number.
    pub number: String,
    /// The invoice date.
    pub date: NaiveDate,
    /// Payable until.
    pub due_date: Option<NaiveDate>,
    /// The supplier.
    pub partner: String,
    /// Total without VAT, in EUR.
    #[serde(with = "rust_decimal::serde::float")]
    pub net: Decimal,
    /// VAT, in EUR.
    #[serde(with = "rust_decimal::serde::float")]
    pub vat: Decimal,
}

fn refused<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::Refused(text.into()))
}

fn problem<T>(field: &str, text: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(vec![FieldProblem::new(field, text)]))
}

/// The side a positive gross amount has on the partner's account.
fn base_side(direction: Direction, kind: InvoiceKind) -> Side {
    let side = match direction {
        Direction::Incoming => Side::Haben,
        Direction::Outgoing => Side::Soll,
    };
    match kind {
        InvoiceKind::Invoice => side,
        InvoiceKind::CreditNote => side.flip(),
    }
}

fn tax_direction(direction: Direction) -> TaxDirection {
    match direction {
        Direction::Incoming => TaxDirection::Input,
        Direction::Outgoing => TaxDirection::Output,
    }
}

/// The VAT rate a posting carries: its automatic account's or its BU key's.
fn rate_of(chart: &Chart, p: &Posting) -> Decimal {
    let automatic = chart
        .account(p.contra_account)
        .and_then(|a| a.automatic.as_ref())
        .map(|a| a.rate);
    let key = p.bu_key.and_then(|k| chart.tax_key(k)).and_then(|k| k.rate);
    automatic.or(key).unwrap_or_default()
}

/// The postings of a document that still count: neither reversals nor
/// reversed.
fn active(ledger: &Ledger, id: InvoiceId) -> Vec<Posting> {
    let all: Vec<&Posting> = ledger
        .postings()
        .filter(|p| p.source_document == id.uuid())
        .collect();
    all.iter()
        .filter(|p| !p.is_storno() && !all.iter().any(|s| s.reverses == Some(p.id)))
        .map(|p| (*p).clone())
        .collect()
}

/// The first open day on or after `date`.
fn open_date(ledger: &Ledger, date: NaiveDate) -> NaiveDate {
    let mut period = Period::of(date);
    if !ledger.is_locked(period) {
        return date;
    }
    while ledger.is_locked(period) {
        period = period.next();
    }
    period.first_day()
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl Workspace {
    /// The accounts an invoice can be booked on, by number.
    #[must_use]
    pub fn accounts(&self, direction: Direction) -> Vec<AccountInfo> {
        let books = self.accounting.books();
        let range = match direction {
            Direction::Incoming => books.chart.expenses,
            Direction::Outgoing => books.chart.income,
        };
        books
            .chart
            .accounts
            .iter()
            .filter(|a| range.contains(a.number))
            .map(|a| AccountInfo {
                number: a.number,
                name: a.name.clone(),
                vat_rate: a.automatic.as_ref().map(|a| a.rate),
            })
            .collect()
    }

    /// The postings of a month, or all, in booking order.
    #[must_use]
    pub fn postings(&self, month: Option<Period>) -> Vec<PostingRow> {
        let books = self.accounting.books();
        let reversed: std::collections::BTreeSet<PostingId> =
            books.ledger.postings().filter_map(|p| p.reverses).collect();
        let name = |n: u32| {
            books
                .chart
                .account(n)
                .map(|a| a.name.clone())
                .or_else(|| {
                    let account = books.parties.accounts().iter().find(|a| a.number == n);
                    account.map(|a| a.name.clone())
                })
                .unwrap_or_default()
        };
        books
            .ledger
            .postings()
            .filter(|p| month.is_none_or(|m| m.contains(p.date)))
            .filter_map(|p| {
                Some(PostingRow {
                    id: p.id.to_string(),
                    document: p.source_document.to_string().parse().ok()?,
                    date: p.date,
                    amount: p.amount,
                    side: p.side,
                    account: p.account,
                    account_name: name(p.account),
                    contra_account: p.contra_account,
                    contra_name: name(p.contra_account),
                    bu_key: p.bu_key,
                    document_number: p.document_field_1.clone(),
                    text: p.text.clone(),
                    reversal: p.is_storno(),
                    reversed: reversed.contains(&p.id),
                    state: if books.ledger.is_locked(Period::of(p.date)) {
                        PostingState::Locked
                    } else {
                        PostingState::Booked
                    },
                })
            })
            .collect()
    }

    fn invoice_row(&self, id: InvoiceId) -> Result<(Document, InvoiceRow)> {
        let d = self.document(id)?.clone();
        let row = self
            .row(&d, &self.accounting.books())
            .ok_or(Error::NoInvoice)?;
        Ok((d, row))
    }

    /// How an invoice would be booked, or is booked now.
    pub fn proposal(&self, id: InvoiceId) -> Result<Proposal> {
        let detail = self.invoice(id)?;
        let row = &detail.row;
        let books = self.accounting.books();
        let base = base_side(row.direction, row.kind);
        let booked = active(&books.ledger, id);
        let draft = match books.reviews.get(&id.uuid()) {
            Some(r) if booked.is_empty() => r.draft.clone(),
            _ => booked,
        };
        let mut lines: Vec<BookingLine> = draft
            .iter()
            .map(|p| BookingLine {
                account: p.contra_account,
                vat_rate: rate_of(books.chart, p),
                gross: if p.side == base { p.amount } else { -p.amount },
            })
            .collect();
        // Accounting has not seen it yet: goods or revenue at each rate.
        if let (true, Some(content)) = (lines.is_empty(), &detail.content) {
            lines = content
                .vat
                .iter()
                .filter_map(|v| {
                    let vat_rate = v.rate.unwrap_or_default().normalize();
                    let account = match row.direction {
                        Direction::Incoming => books.chart.goods_account(vat_rate),
                        Direction::Outgoing => books.chart.revenue_account(vat_rate),
                    }?;
                    Some(BookingLine {
                        account,
                        vat_rate,
                        gross: v.net + v.vat,
                    })
                })
                .collect();
        }
        // Typed in by the owner: one rate, if the amounts say which.
        if let (true, None, Some(net), Some(gross)) =
            (lines.is_empty(), &detail.content, row.net, row.gross)
        {
            let rate = [19, 7, 0].into_iter().map(Decimal::from).find(|r| {
                (net * r / Decimal::ONE_HUNDRED - (gross - net)).abs() <= Decimal::new(2, 2)
            });
            lines.extend(rate.and_then(|vat_rate| {
                let account = match row.direction {
                    Direction::Incoming => books.chart.goods_account(vat_rate),
                    Direction::Outgoing => books.chart.revenue_account(vat_rate),
                }?;
                Some(BookingLine {
                    account,
                    vat_rate,
                    gross,
                })
            }));
        }
        Ok(Proposal {
            invoice: id,
            date: open_date(
                &books.ledger,
                row.date.unwrap_or_else(|| row.received_at.date_naive()),
            ),
            lines,
            reasons: detail.reasons,
        })
    }

    /// Enters what a document without invoice data says. Only while it waits
    /// in review; an e-invoice's data comes from the file and never changes.
    pub fn set_details(&mut self, id: InvoiceId, details: Details) -> Result<()> {
        let (d, row) = self.invoice_row(id)?;
        if d.inbox.is_none() {
            return refused("Die Rechnung ist schon abgelegt und kann nicht mehr geändert werden.");
        }
        if self.invoice(id)?.content.is_some() {
            return refused("Die Angaben stehen in der Rechnungsdatei und gelten unverändert.");
        }
        let mut problems = Vec::new();
        if details.number.trim().is_empty() {
            problems.push(FieldProblem::new("number", "Die Rechnungsnummer fehlt."));
        }
        if details.partner.trim().is_empty() {
            problems.push(FieldProblem::new(
                "partner",
                "Der Name des Lieferanten fehlt.",
            ));
        }
        for (field, a) in [("net", details.net), ("vat", details.vat)] {
            if a.round_dp(2) != a {
                problems.push(FieldProblem::new(
                    field,
                    "Beträge haben höchstens zwei Nachkommastellen.",
                ));
            }
        }
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        let money = |amount| {
            FieldValue::Money(Money {
                amount,
                currency: "EUR".into(),
            })
        };
        let partner = match row.direction {
            Direction::Incoming => "seller_name",
            Direction::Outgoing => "buyer_name",
        };
        let mut fields: Fields = [
            (
                "invoice_number",
                FieldValue::String(details.number.trim().into()),
            ),
            ("invoice_date", FieldValue::Date(details.date)),
            (partner, FieldValue::String(details.partner.trim().into())),
            ("net_total", money(details.net)),
            ("vat_total", money(details.vat)),
            ("gross_total", money(details.net + details.vat)),
            ("amount_due", money(details.net + details.vat)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        if let Some(d) = details.due_date {
            fields.insert("due_date".into(), FieldValue::Date(d));
        }
        Ok(self.intake.vault_mut().set_fields(id, fields)?)
    }

    /// Everything a filed invoice needs is there.
    fn require_complete(&self, d: &Document) -> Result<()> {
        let t = self.vault().types().require(&d.doc_type)?;
        let missing: Vec<FieldProblem> = t
            .fields
            .iter()
            .filter(|f| f.required && !d.fields.contains_key(&f.name))
            .map(|f| {
                FieldProblem::new(
                    match f.name.as_str() {
                        "invoice_number" => "number",
                        "invoice_date" => "date",
                        "gross_total" => "net",
                        _ => "partner",
                    },
                    format!("{} fehlt.", f.label.de),
                )
            })
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid(missing))
        }
    }

    /// Accepts an invoice that waits in review (its supplier, a broken rule)
    /// and lets accounting book it. It stays in review if accounting has a
    /// question of its own; then [`Workspace::confirm`] answers it.
    pub fn accept(&mut self, id: InvoiceId) -> Result<Status> {
        let d = self.document(id)?.clone();
        if d.inbox.is_some() {
            self.require_complete(&d)?;
            self.intake.vault_mut().file(id)?;
            self.desk.set_aside.remove(&id);
            self.intake.propose(id)?;
            self.save()?;
        }
        Ok(self.invoice_row(id)?.1.status)
    }

    /// Lets accounting book the waiting invoices of a supplier whose account
    /// is known by now ([`Booking::remember`]): those where the new supplier
    /// was the only question. Returns how many it booked.
    pub fn accept_like(&mut self, id: InvoiceId) -> Result<usize> {
        let partner = self.invoice_row(id)?.1.partner;
        let waiting: Vec<InvoiceId> = {
            let books = self.accounting.books();
            self.vault()
                .documents()
                .filter(|d| d.inbox.is_some() && !self.desk.set_aside.contains(&d.guid))
                .filter(|d| crate::workspace::string(&d.fields, "seller_name") == partner)
                .filter(|d| {
                    books.reviews.get(&d.guid.uuid()).is_some_and(|r| {
                        let new =
                            |r: &ReviewReason| matches!(r, ReviewReason::UnknownSupplier { .. });
                        !r.reasons.is_empty() && r.reasons.iter().all(new)
                    })
                })
                .map(|d| d.guid)
                .collect()
        };
        let mut booked = 0;
        for id in waiting {
            if self.accept(id)? == Status::Booked {
                booked += 1;
            }
        }
        Ok(booked)
    }

    /// Puts a document aside that is not an invoice to handle (a flyer, a
    /// duplicate). It stays archived; [`Workspace::accept`] and
    /// [`Workspace::confirm`] take it back.
    pub fn set_aside(&mut self, id: InvoiceId) -> Result<()> {
        if self.document(id)?.inbox.is_none() {
            return refused("Die Rechnung ist schon abgelegt. Bitte die Buchung korrigieren.");
        }
        self.desk.set_aside.insert(id);
        self.save()
    }

    /// Books an invoice from review, as proposed or changed.
    pub fn confirm(&mut self, id: InvoiceId, booking: &Booking) -> Result<()> {
        let (d, row) = self.invoice_row(id)?;
        if !active(&self.accounting.books().ledger, id).is_empty() {
            return refused("Die Rechnung ist schon gebucht. Bitte die Buchung korrigieren.");
        }
        self.require_complete(&d)?;
        self.book(id, &d, &row, booking)
    }

    /// Corrects a booked invoice: reverses its postings and books `booking`.
    /// A posting of a locked month is reversed on the booking date.
    pub fn correct(&mut self, id: InvoiceId, booking: &Booking) -> Result<()> {
        let (d, row) = self.invoice_row(id)?;
        if active(&self.accounting.books().ledger, id).is_empty() {
            return refused("Die Rechnung ist noch nicht gebucht.");
        }
        self.book(id, &d, &row, booking)
    }

    fn book(
        &mut self,
        id: InvoiceId,
        d: &Document,
        row: &InvoiceRow,
        booking: &Booking,
    ) -> Result<()> {
        // The partner as the invoice names them, else by name only.
        let invoice = Reading::of(&self.original(id)?, self.zugferd.as_ref())
            .ok()
            .and_then(|r| r.invoice);
        let partner = match (&invoice, row.direction) {
            (Some(i), Direction::Incoming) => Party::from_seller(&i.seller),
            (Some(i), Direction::Outgoing) => Party::from_buyer(&i.buyer),
            (None, _) => Party {
                name: row.partner.clone().unwrap_or_default(),
                ..Party::default()
            },
        };
        let number = row.number.clone().unwrap_or_default();
        let invoice_date = row.date.unwrap_or_else(|| row.received_at.date_naive());
        let date = booking.date.unwrap_or(invoice_date);

        // Everything on copies first: booked as a whole or not at all.
        let (mut ledger, mut parties, chart) = {
            let books = self.accounting.books();
            (books.ledger.clone(), books.parties.clone(), books.chart)
        };
        if ledger.is_locked(Period::of(date)) {
            return problem(
                "date",
                format!(
                    "Der Monat {} ist abgeschlossen. Bitte ein Buchungsdatum ab {} wählen.",
                    date.format("%m/%Y"),
                    open_date(&ledger, date).format("%d.%m.%Y")
                ),
            );
        }
        let total: Decimal = booking.lines.iter().map(|l| l.gross).sum();
        if booking.lines.is_empty() {
            return problem("lines", "Bitte mindestens ein Konto angeben.");
        }
        if row.currency.as_deref() == Some("EUR")
            && let Some(gross) = row.gross
            && gross != total
        {
            return problem(
                "lines",
                format!(
                    "Die Beträge ergeben {} €, die Rechnung lautet auf {} €.",
                    crate::reasons::amount(total),
                    crate::reasons::amount(gross)
                ),
            );
        }
        let role = match row.direction {
            Direction::Incoming => PartyRole::Kreditor,
            Direction::Outgoing => PartyRole::Debitor,
        };
        let (personal, _) = parties.assign(role, &partner).map_err(|_| {
            Error::Refused("Es ist keine Kunden- oder Lieferantennummer mehr frei.".into())
        })?;

        let before = ledger
            .postings()
            .filter(|p| p.source_document == id.uuid())
            .count();
        for p in active(&ledger, id) {
            let day = if ledger.is_locked(Period::of(p.date)) {
                date.max(p.date)
            } else {
                p.date
            };
            ledger
                .reverse(p.id, day)
                .map_err(|e| Error::Refused(format!("Die Buchung wurde nicht storniert: {e}")))?;
        }
        let base = base_side(row.direction, row.kind);
        let mut new = Vec::new();
        for (i, l) in booking.lines.iter().enumerate() {
            let field = format!("lines.{i}");
            if l.gross.is_zero() || l.gross.round_dp(2) != l.gross {
                return problem(
                    &format!("{field}.gross"),
                    "Der Betrag darf nicht null sein und hat höchstens zwei Nachkommastellen.",
                );
            }
            let rate = l.vat_rate.normalize();
            let bu_key = match chart.bu_key_for(l.account, tax_direction(row.direction), rate) {
                Ok(key) => key,
                Err(accounting::chart::TaxMismatch::UnknownAccount(n)) => {
                    return problem(
                        &format!("{field}.account"),
                        format!("Das Konto {n} gibt es nicht."),
                    );
                }
                Err(_) => {
                    return problem(
                        &format!("{field}.vat_rate"),
                        format!(
                            "Das Konto {} passt nicht zum Steuersatz {} %.",
                            l.account,
                            rate.to_string().replace('.', ",")
                        ),
                    );
                }
            };
            let mut amount = l.gross.abs();
            amount.rescale(2);
            let posting = Posting {
                // Unique also when the same invoice is corrected again.
                id: PostingId::derive(id.uuid(), &format!("owner-{before}"), i),
                date,
                amount,
                side: if l.gross > Decimal::ZERO {
                    base
                } else {
                    base.flip()
                },
                account: personal,
                contra_account: l.account,
                bu_key,
                document_field_1: cut(&number, accounting::posting::DOCUMENT_FIELD_1_MAX),
                text: cut(
                    &format!("{} {number}", partner.name),
                    accounting::posting::TEXT_MAX,
                ),
                source_document: id.uuid(),
                reverses: None,
            };
            new.push(
                ledger
                    .post(posting)
                    .map_err(|e| Error::Refused(format!("Die Buchung ist nicht möglich: {e}")))?,
            );
        }

        let vault = self.intake.vault_mut();
        if d.inbox.is_some() {
            vault.file(id)?;
        }
        for p in &new {
            vault.link(id, LinkTarget::Booking(p.to_string()), LinkKind::BookedAs)?;
        }
        {
            let mut books = self.accounting.books();
            books.ledger = ledger;
            books.parties = parties;
            books.reviews.remove(&id.uuid());
            if let (true, Direction::Incoming, [first, rest @ ..]) =
                (booking.remember, row.direction, booking.lines.as_slice())
            {
                let key = partner.key();
                let goods = booking
                    .lines
                    .iter()
                    .all(|l| chart.goods_account(l.vat_rate) == Some(l.account));
                books.rules.suppliers.retain(|r| r.supplier != key);
                if goods || rest.iter().all(|l| l.account == first.account) {
                    books.rules.suppliers.push(SupplierRule {
                        supplier: key,
                        account: if goods {
                            SupplierAccount::Goods
                        } else {
                            SupplierAccount::Account(first.account)
                        },
                    });
                }
            }
        }
        self.desk.set_aside.remove(&id);
        self.save()
    }
}
