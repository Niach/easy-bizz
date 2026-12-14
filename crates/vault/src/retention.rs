//! Retention (Germany): how long a document must be kept, and when the vault
//! proposes to delete it.
//!
//! Periods start at the end of the calendar year of the anchor date (§ 147
//! Abs. 4 AO) and end `years` later on 31 December. Nothing is deleted before
//! that; after it the vault only *proposes* deletion: a person confirms it.
//! A document with personal data under GDPR (HR documents) is proposed for
//! erasure as soon as its period ends, as a duty rather than an option.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::doctype::DocType;
use crate::model::{Document, FieldValue, Guid};

/// The statutory retention categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Buchungsbelege, incl. invoices: 8 years since BEG IV (from 1.1.2025).
    Buchungsbeleg,
    /// Books, records, inventories, opening balances, financial statements:
    /// 10 years.
    Buch,
    /// Business letters received and sent: 6 years.
    Handelsbrief,
    /// The payroll account (Lohnkonto): 6 years after the last entry.
    Lohnkonto,
    /// No statutory duty.
    Keine,
}

impl Category {
    /// Every category, as named in the schema.
    pub const ALL: &[Category] = &[
        Category::Buchungsbeleg,
        Category::Buch,
        Category::Handelsbrief,
        Category::Lohnkonto,
        Category::Keine,
    ];

    /// The statutory minimum in Germany, in years.
    #[must_use]
    pub fn min_years_de(self) -> u32 {
        match self {
            Category::Buchungsbeleg => 8,
            Category::Buch => 10,
            Category::Handelsbrief | Category::Lohnkonto => 6,
            Category::Keine => 0,
        }
    }
}

/// The last day a document must be kept in Germany: 31 December of the
/// anchor year + `years`. The anchor is the type's `anchor_field` if the
/// document has it (a contract's end), else the document date.
#[must_use]
pub fn keep_until_de(doc: &Document, t: &DocType) -> NaiveDate {
    let r = &t.retention.de;
    let anchor = r
        .anchor_field
        .as_ref()
        .and_then(|f| match doc.fields.get(f) {
            Some(FieldValue::Date(d)) => Some(*d),
            _ => None,
        })
        .unwrap_or(doc.date);
    i32::try_from(r.years).map_or(NaiveDate::MAX, |y| {
        end_of_year(anchor.year().saturating_add(y))
    })
}

fn end_of_year(year: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, 12, 31).unwrap_or(NaiveDate::MAX)
}

/// Whether a document may be deleted on `today`.
#[must_use]
pub fn may_delete(doc: &Document, t: &DocType, today: NaiveDate) -> bool {
    today > keep_until_de(doc, t)
}

/// Why a deletion is proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalReason {
    /// The retention period ended; deleting is allowed.
    Expired,
    /// Personal data whose period ended: GDPR requires erasure.
    GdprErasure,
}

/// A document the vault proposes to delete. Nothing is deleted until a
/// person confirms with [`crate::Vault::delete`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletionProposal {
    /// The document.
    pub guid: Guid,
    /// Its type.
    pub doc_type: String,
    /// The last day it had to be kept.
    pub kept_until: NaiveDate,
    /// Why.
    pub reason: ProposalReason,
}

/// The proposal for one document on `today`, if any.
#[must_use]
pub fn proposal(doc: &Document, t: &DocType, today: NaiveDate) -> Option<DeletionProposal> {
    may_delete(doc, t, today).then(|| DeletionProposal {
        guid: doc.guid,
        doc_type: t.id.clone(),
        kept_until: keep_until_de(doc, t),
        reason: if t.retention.de.gdpr {
            ProposalReason::GdprErasure
        } else {
            ProposalReason::Expired
        },
    })
}
