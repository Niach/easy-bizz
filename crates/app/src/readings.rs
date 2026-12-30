//! Plain PDFs: the reader finds what they seem to say, the owner confirms it
//! or puts them aside. Until then it is a suggestion that nothing counts.
//!
//! The shell takes a [`ReadJob`], runs it while the workspace is free, and
//! hands the result back ([`Workspace::read`]).

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use docread::worker::Reader;
use docread::{Business, Kind, Known, Suggestion, Value};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use vault::{Document, FieldValue};

use crate::error::Result;
use crate::view::{Direction, InvoiceId, InvoiceKind};
use crate::workspace::{Workspace, date, direction, string};

/// Raised when the reader finds more than before: documents that still wait
/// are read again.
const VERSION: u32 = 1;

/// What the reader found, by document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Readings {
    version: u32,
    /// `None` for a file that cannot be read.
    found: BTreeMap<InvoiceId, Option<Suggestion>>,
    /// Probably no invoice, but the owner wants to look at it.
    kept: BTreeSet<InvoiceId>,
}

impl Default for Readings {
    fn default() -> Self {
        Readings {
            version: VERSION,
            found: BTreeMap::new(),
            kept: BTreeSet::new(),
        }
    }
}

impl Readings {
    pub fn suggestion(&self, id: InvoiceId) -> Option<&Suggestion> {
        self.found.get(&id)?.as_ref()
    }
}

/// The reader's suggestion for a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggested {
    /// Invoice or credit note.
    pub kind: InvoiceKind,
    /// The supplier.
    pub supplier: Option<String>,
    /// The number.
    pub number: Option<String>,
    /// The invoice date.
    pub date: Option<NaiveDate>,
    /// Payable until.
    pub due_date: Option<NaiveDate>,
    /// Total with VAT, in EUR.
    #[serde(with = "rust_decimal::serde::float_option")]
    pub gross: Option<Decimal>,
    /// A scan too poor to read.
    pub hard_to_read: bool,
}

/// The plain PDFs that wait.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    /// How many there are, read or not.
    pub total: usize,
    /// How many are read.
    pub read: usize,
    /// Probably no invoices, the oldest first.
    pub sort_out: Vec<InvoiceId>,
    /// To confirm, the oldest first.
    pub review: Vec<InvoiceId>,
}

/// A file to read, outside the workspace.
#[derive(Debug, Clone)]
pub struct ReadJob {
    id: InvoiceId,
    bytes: Vec<u8>,
    known: Known,
}

impl ReadJob {
    /// Reads it. Takes a few seconds at most, longer for a poor scan.
    #[must_use]
    pub fn run(&self, reader: &Reader) -> Option<Suggestion> {
        reader.suggest(self.bytes.clone(), &self.known).ok()
    }
}

/// Received, waits, and nothing about it is known: a plain PDF.
fn is_plain(d: &Document) -> bool {
    direction(d) == Some(Direction::Incoming)
        && d.inbox.is_some()
        && d.media_type == "application/pdf"
        && string(&d.fields, "invoice_number").is_none()
        && string(&d.fields, "seller_name").is_none()
}

impl Workspace {
    /// The plain PDFs that wait, the oldest first. A second copy of a file
    /// is not among them: it is said to be one.
    fn plain(&self) -> Vec<InvoiceId> {
        let mut seen = BTreeSet::new();
        let mut all: Vec<&Document> = self.vault().documents().collect();
        all.sort_by_key(|d| (d.inbox.is_some(), d.provenance.received_at));
        all.into_iter()
            .filter(|d| seen.insert(d.sha256) && is_plain(d))
            .filter(|d| !self.desk.set_aside.contains(&d.guid))
            .map(|d| d.guid)
            .collect()
    }

    /// Where reading, sorting out and confirming stand.
    #[must_use]
    pub fn queue(&self) -> Queue {
        let mut queue = Queue::default();
        for id in self.plain() {
            queue.total += 1;
            let Some(found) = self.readings.found.get(&id) else {
                continue;
            };
            queue.read += 1;
            match found.as_ref().map(|s| s.kind) {
                Some(Kind::Other(_)) if !self.readings.kept.contains(&id) => {
                    queue.sort_out.push(id);
                }
                Some(_) => queue.review.push(id),
                // Damaged or with a password: the owner opens it.
                None => {}
            }
        }
        queue
    }

    /// The next file to read: the newest, which the owner waits for.
    pub fn next_to_read(&mut self) -> Result<Option<ReadJob>> {
        if self.readings.version != VERSION {
            self.readings = Readings {
                kept: std::mem::take(&mut self.readings.kept),
                ..Readings::default()
            };
        }
        let waiting = self.plain();
        let next = waiting.iter().rev();
        let mut next = next.filter(|id| !self.readings.found.contains_key(id));
        let Some(id) = next.next().copied() else {
            return Ok(None);
        };
        Ok(Some(ReadJob {
            id,
            bytes: self.original(id)?,
            known: self.known(),
        }))
    }

    /// Keeps what a [`ReadJob`] found.
    pub fn read(&mut self, job: &ReadJob, found: Option<Suggestion>) -> Result<()> {
        // Confirmed or put aside in the meantime.
        if !self.plain().contains(&job.id) {
            return Ok(());
        }
        self.readings.found.insert(job.id, found);
        self.state.save_readings(&self.readings)
    }

    /// Us, and the suppliers of the invoices filed so far.
    fn known(&self) -> Known {
        let c = &self.settings.company;
        let mut suppliers: BTreeMap<String, Business> = BTreeMap::new();
        for d in self.vault().documents() {
            if direction(d) != Some(Direction::Incoming) {
                continue;
            }
            let Some(name) = string(&d.fields, "seller_name") else {
                continue;
            };
            let known = suppliers.entry(name.clone()).or_insert_with(|| Business {
                name,
                ..Business::default()
            });
            if let Some(id) = string(&d.fields, "seller_vat_id") {
                known.vat_id = id;
            }
            if let Some(FieldValue::Iban(iban)) = d.fields.get("seller_iban") {
                known.iban.clone_from(iban);
            }
        }
        Known {
            own: Business {
                name: c.name.clone(),
                vat_id: c.vat_id.clone(),
                iban: c.iban.clone(),
            },
            suppliers: suppliers.into_values().collect(),
        }
    }

    /// What the reader found in a document that still waits.
    #[must_use]
    pub fn suggestion(&self, id: InvoiceId) -> Option<&Suggestion> {
        self.readings.suggestion(id)
    }

    /// The owner wants to look at these although they are probably no
    /// invoices.
    pub fn keep_for_review(&mut self, ids: &[InvoiceId]) -> Result<()> {
        self.readings.kept.extend(ids);
        self.state.save_readings(&self.readings)
    }

    /// It is confirmed: the document's own data counts from now on.
    pub(crate) fn forget_reading(&mut self, id: InvoiceId) -> Result<()> {
        let known = self.readings.found.remove(&id).is_some();
        if self.readings.kept.remove(&id) || known {
            self.state.save_readings(&self.readings)?;
        }
        Ok(())
    }

    /// For the list; `None` if it is probably no invoice.
    pub(crate) fn suggested(&self, d: &Document) -> Option<Suggested> {
        let s = self.readings.suggestion(d.guid)?;
        let kept = || self.readings.kept.contains(&d.guid);
        if !is_plain(d) || date(&d.fields, "invoice_date").is_some() {
            return None;
        }
        let kind = match s.kind {
            Kind::CreditNote => InvoiceKind::CreditNote,
            Kind::Invoice => InvoiceKind::Invoice,
            Kind::Other(_) if kept() => InvoiceKind::Invoice,
            Kind::Other(_) => return None,
        };
        fn value<T: Clone>(v: &Option<Value<T>>) -> Option<T> {
            v.as_ref().map(|v| v.value.clone())
        }
        Some(Suggested {
            kind,
            supplier: value(&s.supplier),
            number: value(&s.number),
            date: value(&s.date),
            due_date: value(&s.due_date),
            gross: value(&s.gross),
            hard_to_read: s.hard_to_read,
        })
    }
}
