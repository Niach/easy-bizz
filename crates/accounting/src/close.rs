//! The monthly close checklist: what is still missing before a period can be
//! locked. Pure functions over what the vault, the register and the bank
//! statement hold; nothing here reads storage.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{NaiveDate, Weekday};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::posting::{Period, Posting};

/// A vault document that may need a posting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRef {
    /// The vault GUID.
    pub id: Uuid,
    /// The document date.
    pub date: NaiveDate,
    /// A label for the list (type and number).
    pub label: String,
}

/// When the shop is open.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OpeningDays {
    /// Regular opening weekdays.
    pub weekdays: Vec<Weekday>,
    /// Days closed although a regular weekday (holidays, holidays off).
    #[serde(default)]
    pub closed: BTreeSet<NaiveDate>,
    /// Days open although not a regular weekday (verkaufsoffener Sonntag).
    #[serde(default)]
    pub extra_open: BTreeSet<NaiveDate>,
}

impl OpeningDays {
    /// Monday to Saturday.
    pub fn mon_to_sat() -> Self {
        use Weekday::*;
        OpeningDays {
            weekdays: vec![Mon, Tue, Wed, Thu, Fri, Sat],
            ..OpeningDays::default()
        }
    }

    /// Whether the shop is open on `date`.
    pub fn is_open(&self, date: NaiveDate) -> bool {
        use chrono::Datelike;
        self.extra_open.contains(&date)
            || (self.weekdays.contains(&date.weekday()) && !self.closed.contains(&date))
    }
}

/// A closing as the checklist sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingRef {
    /// The register.
    pub register_id: String,
    /// The business day.
    pub date: NaiveDate,
    /// Z_NR (alphanumeric since DSFinV-K 3.0).
    pub z_number: String,
}

impl From<&crate::cash::CashClosing> for ClosingRef {
    fn from(c: &crate::cash::CashClosing) -> Self {
        ClosingRef {
            register_id: c.register_id.clone(),
            date: c.date,
            z_number: c.z_number.clone(),
        }
    }
}

/// One bank statement line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankItem {
    /// The line's id (statement GUID and line number, or the bank's
    /// reference).
    pub id: String,
    /// Booking date.
    pub date: NaiveDate,
    /// Signed amount.
    pub amount: Decimal,
    /// Purpose (Verwendungszweck).
    pub purpose: String,
    /// The document that explains it (an invoice, a closing), once matched.
    pub explained_by: Option<Uuid>,
}

/// The inputs of one period's checklist.
#[derive(Debug, Clone, Copy)]
pub struct CloseInputs<'a> {
    /// The period.
    pub period: Period,
    /// The vault documents that need a posting.
    pub documents: &'a [DocumentRef],
    /// The postings booked (all periods: a document dated in this period
    /// may be booked in the next).
    pub postings: &'a [Posting],
    /// Opening days.
    pub opening_days: &'a OpeningDays,
    /// The registers that must close every opening day.
    pub registers: &'a [String],
    /// The closings received.
    pub closings: &'a [ClosingRef],
    /// The bank statement lines of the period.
    pub bank_items: &'a [BankItem],
}

/// A register's gap in its Z numbers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZGap {
    /// The register.
    pub register_id: String,
    /// The last number before the gap.
    pub after: u64,
    /// The next number seen.
    pub next: u64,
}

/// A missing cash day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingCashDay {
    /// The register.
    pub register_id: String,
    /// The opening day without a closing.
    pub date: NaiveDate,
}

/// What is still missing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Checklist {
    /// Documents of the period without a posting.
    pub unbooked_documents: Vec<DocumentRef>,
    /// Opening days without a Z-Bon, per register.
    pub missing_cash_days: Vec<MissingCashDay>,
    /// Gaps in the Z numbers (a closing lost between two received ones).
    pub z_number_gaps: Vec<ZGap>,
    /// Bank lines of the period that no document explains.
    pub unexplained_bank_items: Vec<BankItem>,
}

impl Checklist {
    /// Whether nothing is missing: the period may be locked.
    pub fn is_complete(&self) -> bool {
        self.unbooked_documents.is_empty()
            && self.missing_cash_days.is_empty()
            && self.z_number_gaps.is_empty()
            && self.unexplained_bank_items.is_empty()
    }
}

/// Documents dated in `period` that no posting names as its source.
pub fn unbooked_documents(
    period: Period,
    documents: &[DocumentRef],
    postings: &[Posting],
) -> Vec<DocumentRef> {
    let booked: BTreeSet<Uuid> = postings.iter().map(|p| p.source_document).collect();
    documents
        .iter()
        .filter(|d| period.contains(d.date) && !booked.contains(&d.id))
        .cloned()
        .collect()
}

/// Opening days of `period` on which a register has no closing.
pub fn missing_cash_days(
    period: Period,
    opening_days: &OpeningDays,
    registers: &[String],
    closings: &[ClosingRef],
) -> Vec<MissingCashDay> {
    let have: BTreeSet<(&str, NaiveDate)> = closings
        .iter()
        .map(|c| (c.register_id.as_str(), c.date))
        .collect();
    let have = &have;
    period
        .days()
        .filter(|d| opening_days.is_open(*d))
        .flat_map(|date| {
            registers
                .iter()
                .filter(move |r| !have.contains(&(r.as_str(), date)))
                .map(move |r| MissingCashDay {
                    register_id: r.clone(),
                    date,
                })
        })
        .collect()
}

/// Gaps between consecutive Z numbers of each register. Only numeric Z
/// numbers count: an alphanumeric Z_NR (DSFinV-K 3.0) has no order to
/// check, so such a register is checked by its opening days alone
/// ([`missing_cash_days`]).
pub fn z_number_gaps(closings: &[ClosingRef]) -> Vec<ZGap> {
    let mut by_register: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    for c in closings {
        if let Ok(n) = c.z_number.parse::<u64>() {
            by_register
                .entry(c.register_id.as_str())
                .or_default()
                .insert(n);
        }
    }
    let mut gaps = Vec::new();
    for (register, numbers) in by_register {
        let numbers: Vec<u64> = numbers.into_iter().collect();
        for w in numbers.windows(2) {
            if w[1] != w[0] + 1 {
                gaps.push(ZGap {
                    register_id: register.to_owned(),
                    after: w[0],
                    next: w[1],
                });
            }
        }
    }
    gaps
}

/// Bank lines of `period` without an explaining document.
pub fn unexplained_bank_items(period: Period, items: &[BankItem]) -> Vec<BankItem> {
    items
        .iter()
        .filter(|i| period.contains(i.date) && i.explained_by.is_none())
        .cloned()
        .collect()
}

/// The full checklist.
pub fn checklist(inputs: CloseInputs<'_>) -> Checklist {
    let in_period: Vec<ClosingRef> = inputs
        .closings
        .iter()
        .filter(|c| inputs.period.contains(c.date))
        .cloned()
        .collect();
    Checklist {
        unbooked_documents: unbooked_documents(inputs.period, inputs.documents, inputs.postings),
        missing_cash_days: missing_cash_days(
            inputs.period,
            inputs.opening_days,
            inputs.registers,
            inputs.closings,
        ),
        z_number_gaps: z_number_gaps(&in_period),
        unexplained_bank_items: unexplained_bank_items(inputs.period, inputs.bank_items),
    }
}
