//! Accounting behind intake (feature `intake`): [`Accounting`] implements
//! [`intake::PostingHandoff`].
//!
//! | booking kind | what happens |
//! |---|---|
//! | `incoming_invoice`, `outgoing_invoice` | the original is read as an e-invoice, [`invoice::propose`] |
//! | the same with a payload | the payload is a [`Stated`] invoice: what a person confirmed about a file that is no e-invoice |
//! | `cash_closing` | the payload is a [`CashClosing`] (intake adds `source_document`), [`cash::propose`] |
//! | `cash_receipt` | **no postings**: the receipt is linked `part_of` its closing and `booked_as` the closing's postings |
//! | anything else | nothing |
//!
//! A sure proposal is booked into the [`Ledger`] at once; a
//! [`Outcome::NeedsReview`] and a proposal the ledger refuses (its period is
//! locked) are kept in [`Books::reviews`] and the document goes back to the
//! owner's inbox. Booking is idempotent: posting ids derive from the
//! document, so a document handed off twice books nothing new.
//!
//! A receipt names its closing in its payload, `{"register_id",
//! "z_number"}`. A receipt whose closing is not booked yet (not received,
//! or in review) waits and is linked when the closing is booked.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use einvoice::model::{Invoice, VatBreakdown};
use intake::{Handoff, PostingHandoff, PostingRequest};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vault::{BookingKind, Guid, Link, LinkKind, LinkTarget};

use crate::cash::{self, CashClosing};
use crate::chart::Chart;
use crate::invoice::{self, Direction};
use crate::parties::PersonalAccounts;
use crate::posting::{AccountNumber, Ledger, Posting, PostingError, PostingId};
use crate::rules::{Outcome, PostingRules, Review, ReviewReason};

/// A closing as receipts name it: register and Z_NR.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClosingKey {
    /// Z_KASSE_ID.
    pub register_id: String,
    /// Z_NR.
    #[serde(deserialize_with = "crate::cash::z_number")]
    pub z_number: String,
}

/// What a person confirmed about a received invoice that is no e-invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stated {
    /// Its number.
    pub number: String,
    /// Its date.
    pub date: chrono::NaiveDate,
    /// A credit note; the amounts are positive all the same.
    pub credit_note: bool,
    /// The supplier's name.
    pub supplier: String,
    /// The supplier's VAT ID.
    pub vat_id: Option<String>,
    /// Rate in percent, net amount and VAT. Empty if the rates are unknown.
    pub vat: Vec<(Decimal, Decimal, Decimal)>,
    /// Total with VAT.
    pub gross: Decimal,
    /// Still to pay.
    pub due: Decimal,
}

impl Stated {
    fn invoice(self) -> Invoice {
        let mut invoice = Invoice {
            number: self.number,
            issue_date: self.date,
            type_code: if self.credit_note { "381" } else { "380" }.into(),
            currency_code: "EUR".into(),
            ..Invoice::default()
        };
        invoice.seller.name = self.supplier;
        invoice.seller.vat_identifier = self.vat_id;
        invoice.vat_breakdown = self
            .vat
            .into_iter()
            .map(|(rate, net, vat)| VatBreakdown {
                taxable_amount: net,
                tax_amount: vat,
                // Why there is no VAT, the owner says with the account.
                category_code: if rate.is_zero() { "E" } else { "S" }.into(),
                rate: Some(rate),
                ..VatBreakdown::default()
            })
            .collect();
        invoice.totals.total_with_vat = self.gross;
        invoice.totals.prepaid_amount =
            Some(self.gross - self.due).filter(|paid| *paid > Decimal::ZERO);
        invoice
    }
}

/// The [`Books`] as stored: plain lists, without the chart (it ships with the
/// app).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BooksSnapshot {
    /// [`Books::rules`].
    pub rules: PostingRules,
    /// [`Books::parties`].
    pub parties: PersonalAccounts,
    /// [`Books::ledger`].
    pub ledger: Ledger,
    /// [`Books::reviews`].
    pub reviews: Vec<Review>,
    /// [`Books::receipts`].
    pub receipts: Vec<(Guid, Guid)>,
    /// The closings received, by register and number.
    pub closings: Vec<(ClosingKey, Guid)>,
    /// Receipts waiting for their closing.
    pub waiting: Vec<(ClosingKey, Vec<Guid>)>,
}

/// The books one business keeps.
#[derive(Debug, Clone)]
pub struct Books {
    /// The chart.
    pub chart: &'static Chart,
    /// The owner's posting rules.
    pub rules: PostingRules,
    /// Debitoren and Kreditoren.
    pub parties: PersonalAccounts,
    /// The postings.
    pub ledger: Ledger,
    /// What waits for the owner, by document.
    pub reviews: BTreeMap<Uuid, Review>,
    /// Receipt → its closing.
    pub receipts: BTreeMap<Guid, Guid>,
    closings: BTreeMap<ClosingKey, Guid>,
    waiting: BTreeMap<ClosingKey, Vec<Guid>>,
}

impl Books {
    /// Empty books on `chart`.
    pub fn new(chart: &'static Chart, rules: PostingRules, parties: PersonalAccounts) -> Self {
        Books {
            chart,
            rules,
            parties,
            ledger: Ledger::new(),
            reviews: BTreeMap::new(),
            receipts: BTreeMap::new(),
            closings: BTreeMap::new(),
            waiting: BTreeMap::new(),
        }
    }

    /// The books as a value to store.
    pub fn snapshot(&self) -> BooksSnapshot {
        BooksSnapshot {
            rules: self.rules.clone(),
            parties: self.parties.clone(),
            ledger: self.ledger.clone(),
            reviews: self.reviews.values().cloned().collect(),
            receipts: self.receipts.iter().map(|(a, b)| (*a, *b)).collect(),
            closings: self.closings.clone().into_iter().collect(),
            waiting: self.waiting.clone().into_iter().collect(),
        }
    }

    /// The books a snapshot holds, on `chart`.
    pub fn restore(chart: &'static Chart, s: BooksSnapshot) -> Self {
        Books {
            chart,
            rules: s.rules,
            parties: s.parties,
            ledger: s.ledger,
            reviews: s
                .reviews
                .into_iter()
                .map(|r| (r.source_document, r))
                .collect(),
            receipts: s.receipts.into_iter().collect(),
            closings: s.closings.into_iter().collect(),
            waiting: s.waiting.into_iter().collect(),
        }
    }

    /// Moves the books to `chart`: postings, drafts in review and the owner's
    /// rules get the accounts with the same meaning; personal accounts stay.
    /// All or nothing, and refused once a period is locked: what the tax
    /// adviser has must match what is here.
    pub fn change_chart(&mut self, chart: &'static Chart) -> Result<(), PostingError> {
        if chart.chart == self.chart.chart {
            return Ok(());
        }
        let personal = *self.chart.debitor_range().start();
        let old = self.chart;
        let to = |n: AccountNumber| {
            if n >= personal {
                Some(n)
            } else {
                old.counterpart(n, chart)
            }
        };
        let mut books = self.clone();
        books.chart = chart;
        books.ledger.renumber(to)?;
        for p in books.reviews.values_mut().flat_map(|r| &mut r.draft) {
            p.renumber(to)?;
        }
        books.rules.renumber(to)?;
        *self = books;
        Ok(())
    }

    /// The postings booked for `document`; for a receipt, its closing's.
    pub fn postings_of(&self, document: Guid) -> Vec<&Posting> {
        let source = self.receipts.get(&document).copied().unwrap_or(document);
        self.ledger
            .postings()
            .filter(|p| p.source_document == source.uuid())
            .collect()
    }

    /// Handles one request.
    pub fn handle(&mut self, r: &PostingRequest) -> Handoff {
        let document = r.guid.uuid();
        let mut closing_key = None;
        let outcome = match r.booking {
            BookingKind::IncomingInvoice => self.invoice(r, Direction::Incoming),
            BookingKind::OutgoingInvoice => self.invoice(r, Direction::Outgoing),
            BookingKind::CashClosing => match closing(r) {
                Ok(c) => {
                    let key = ClosingKey {
                        register_id: c.register_id.clone(),
                        z_number: c.z_number.clone(),
                    };
                    self.closings.insert(key.clone(), r.guid);
                    closing_key = Some(key);
                    Ok(cash::propose(self.chart, &self.rules, &c))
                }
                Err(e) => Err(e),
            },
            BookingKind::CashReceipt => return self.receipt(r),
            _ => return Handoff::default(),
        };
        let review = match outcome {
            Err(message) => Review {
                source_document: document,
                reasons: vec![ReviewReason::Unreadable { message }],
                draft: Vec::new(),
                new_personal_account: None,
            },
            Ok(Outcome::Proposal(p)) => match self.book(&p.postings) {
                Ok(ids) => {
                    self.reviews.remove(&document);
                    let bookings: Vec<String> = ids.iter().map(ToString::to_string).collect();
                    // Receipts that arrived before their closing.
                    let waiting = closing_key
                        .and_then(|k| self.waiting.remove(&k))
                        .unwrap_or_default();
                    let links = waiting
                        .into_iter()
                        .flat_map(|receipt| self.link_receipt(receipt, r.guid, &bookings))
                        .collect();
                    return Handoff {
                        bookings,
                        links,
                        review: None,
                    };
                }
                Err(e) => Review {
                    source_document: document,
                    reasons: vec![ReviewReason::Refused {
                        message: e.to_string(),
                    }],
                    draft: p.postings,
                    new_personal_account: p.new_personal_account,
                },
            },
            Ok(Outcome::NeedsReview(review)) => review,
        };
        let reason = review
            .reasons
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        self.reviews.insert(document, review);
        Handoff {
            review: Some(reason),
            ..Handoff::default()
        }
    }

    /// Books all postings, or none. Postings already booked (the same
    /// document handed off again) are skipped.
    fn book(&mut self, postings: &[Posting]) -> Result<Vec<PostingId>, PostingError> {
        let new: Vec<Posting> = postings
            .iter()
            .filter(|p| self.ledger.get(p.id).is_none())
            .cloned()
            .collect();
        self.ledger.post_all(new)?;
        Ok(postings.iter().map(|p| p.id).collect())
    }

    fn invoice(&mut self, r: &PostingRequest, direction: Direction) -> Result<Outcome, String> {
        let invoice = match &r.payload {
            Some(stated) => serde_json::from_value::<Stated>(stated.clone())
                .map_err(|e| format!("the stated invoice: {e}"))?
                .invoice(),
            None => {
                let doc = einvoice::read(&r.original);
                doc.map_err(|e| format!("not an e-invoice: {e}"))?.invoice
            }
        };
        Ok(invoice::propose(
            self.chart,
            &self.rules,
            &mut self.parties,
            &invoice,
            direction,
            r.guid.uuid(),
        ))
    }

    /// A receipt is never booked on its own: its closing books the day.
    fn receipt(&mut self, r: &PostingRequest) -> Handoff {
        let Some(key) = r
            .payload
            .clone()
            .and_then(|p| serde_json::from_value::<ClosingKey>(p).ok())
        else {
            return Handoff {
                review: Some("the receipt names no closing".into()),
                ..Handoff::default()
            };
        };
        let receipt = r.guid;
        let booked = self.closings.get(&key).copied().map(|closing| {
            let bookings: Vec<String> = self
                .postings_of(closing)
                .iter()
                .map(|p| p.id.to_string())
                .collect();
            (closing, bookings)
        });
        match booked {
            Some((closing, bookings)) if !bookings.is_empty() => Handoff {
                links: self.link_receipt(receipt, closing, &bookings),
                ..Handoff::default()
            },
            // The closing is not booked yet (not received, or in review).
            _ => {
                self.waiting.entry(key).or_default().push(receipt);
                Handoff::default()
            }
        }
    }

    fn link_receipt(&mut self, receipt: Guid, closing: Guid, bookings: &[String]) -> Vec<Link> {
        self.receipts.insert(receipt, closing);
        std::iter::once(Link {
            from: receipt,
            to: LinkTarget::Document(closing),
            kind: LinkKind::PartOf,
        })
        .chain(bookings.iter().map(|b| Link {
            from: receipt,
            to: LinkTarget::Booking(b.clone()),
            kind: LinkKind::BookedAs,
        }))
        .collect()
    }
}

/// The closing of a `cash_closing` request: its payload with the document
/// as `source_document`.
fn closing(r: &PostingRequest) -> Result<CashClosing, String> {
    let mut payload = r
        .payload
        .clone()
        .ok_or("the closing has no CashClosing payload")?;
    let object = payload
        .as_object_mut()
        .ok_or("the closing payload is not an object")?;
    object.insert(
        "source_document".into(),
        serde_json::Value::String(r.guid.to_string()),
    );
    serde_json::from_value(payload).map_err(|e| format!("the closing payload: {e}"))
}

/// The books as intake's posting hand-off; clones share the books.
#[derive(Debug, Clone)]
pub struct Accounting(Arc<Mutex<Books>>);

impl Accounting {
    /// Hands documents to `books`.
    pub fn new(books: Books) -> Self {
        Accounting(Arc::new(Mutex::new(books)))
    }

    /// The books.
    pub fn books(&self) -> MutexGuard<'_, Books> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl PostingHandoff for Accounting {
    fn propose(&mut self, request: &PostingRequest) -> intake::Result<Handoff> {
        Ok(self.books().handle(request))
    }
}
