//! Posting proposals from POS closings (Z-Bon, Kassenabschluss).
//!
//! [`CashClosing`] is the intake type: the DSFinV-K intake extension
//! maps a Kassenabschluss into it, so it stays close to the DSFinV-K
//! closing files: `Stamm_Abschluss` (Z_KASSE_ID, Z_NR, Z_BUCHUNGSTAG),
//! `Z_GV_Typ` (business-case totals by GV_TYP and UST_SCHLUESSEL) and
//! `Z_Zahlart` (payment totals by ZAHLART_TYP).
//!
//! The postings follow the usual DATEV way for a shop: every sale goes
//! through the Kasse, then the non-cash payments go out of it again:
//!
//! | | Konto | S/H | Gegenkonto |
//! |---|---|---|---|
//! | sales 19 % / 7 % (gross) | Kasse | S | Erlöse 19 % / 7 % (AM, no BU key) |
//! | EC card | Geldtransit | S | Kasse |
//! | credit card | Kreditkartenabrechnung | S | Kasse |
//! | Privatentnahme / -einlage, Geldtransit | Kasse | H / S | Privat / Geldtransit |
//!
//! Cash payments need no posting: they stay in the Kasse.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::chart::{Chart, TaxDirection};
use crate::posting::{AccountNumber, DOCUMENT_FIELD_1_MAX, Posting, PostingId, Side, TEXT_MAX};
use crate::rules::{Outcome, PostingRules, Proposal, Review, ReviewReason};

/// A POS daily closing (Z-Bon).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CashClosing {
    /// The business day closed (Z_BUCHUNGSTAG).
    pub date: NaiveDate,
    /// The register (Z_KASSE_ID).
    pub register_id: String,
    /// The closing number (Z_NR): alphanumeric since DSFinV-K 3.0. A JSON
    /// number is read as its digits.
    #[serde(deserialize_with = "z_number")]
    pub z_number: String,
    /// Sales by VAT key: the `Z_GV_Typ` rows with GV_TYP `Umsatz`, gross
    /// (Z_UMS_BRUTTO).
    pub sales_by_vat_rate: Vec<VatSales>,
    /// Payments by type: the `Z_Zahlart` rows (Z_ZAHLART_BETRAG).
    pub payments_by_type: Vec<PaymentTotal>,
    /// The other `Z_GV_Typ` rows (Privatentnahme, Geldtransit, vouchers, …),
    /// gross, signed as the register records them (cash out negative).
    #[serde(default)]
    pub other_business_cases: Vec<BusinessCaseTotal>,
    /// The vault document of the closing.
    pub source_document: Uuid,
}

/// Z_NR as a string, from a JSON string or a whole number (DSFinV-K 2.x
/// exports and older payloads write it numeric).
pub(crate) fn z_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Z {
        Text(String),
        Number(u64),
    }
    Ok(match Z::deserialize(d)? {
        Z::Text(s) => s,
        Z::Number(n) => n.to_string(),
    })
}

/// The sales of one VAT key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VatSales {
    /// DSFinV-K UST_SCHLUESSEL: 1 = 19 %, 2 = 7 %, … ([`dsfinvk_vat_rate`]).
    pub vat_key: u16,
    /// Gross sales (Z_UMS_BRUTTO).
    pub gross: Decimal,
}

/// The total of one payment type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentTotal {
    /// ZAHLART_TYP.
    pub payment_type: PaymentType,
    /// ZAHLART_NAME, the register's own name (e.g. `girocard`, `Visa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Z_ZAHLART_BETRAG.
    pub amount: Decimal,
}

/// A business-case total other than sales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessCaseTotal {
    /// GV_TYP as written (e.g. `Privatentnahme`).
    pub kind: String,
    /// UST_SCHLUESSEL, when the case carries VAT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vat_key: Option<u16>,
    /// Gross amount (Z_UMS_BRUTTO), signed.
    pub gross: Decimal,
}

/// DSFinV-K ZAHLART_TYP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PaymentType {
    /// Cash.
    Bar,
    /// Non-cash, unspecified.
    Unbar,
    /// No payment (e.g. on account).
    Keine,
    /// EC card / girocard.
    #[serde(rename = "ECKarte")]
    EcKarte,
    /// Credit card.
    Kreditkarte,
    /// Electronic payment service (PayPal, …).
    ElZahlungsdienstleister,
    /// Stored-value card.
    Guthabenkarte,
}

/// The VAT rate of a DSFinV-K UST_SCHLUESSEL (DSFinV-K Anlage 2) on
/// `date`, for the keys the rules book:
///
/// - 1 (allgemeiner Steuersatz) = 19 %, 16 % from 2020-07-01 to 2020-12-31;
/// - 2 (ermäßigter Steuersatz) = 7 %, 5 % in the same half year;
/// - 8 (§ 12 Abs. 3 UStG) = 0 %;
/// - the historical keys 11 = 19 %, 12 = 7 %, 21 = 16 %, 22 = 5 %.
///
/// The others (average rates of § 24 UStG, not taxable, tax-free, not
/// determinable, individual keys from 1000) need review.
pub fn dsfinvk_vat_rate(key: u16, date: NaiveDate) -> Option<Decimal> {
    let covid = NaiveDate::from_ymd_opt(2020, 7, 1).expect("date") <= date
        && date <= NaiveDate::from_ymd_opt(2020, 12, 31).expect("date");
    match key {
        1 if covid => Some(Decimal::from(16)),
        1 | 11 => Some(Decimal::from(19)),
        2 if covid => Some(Decimal::from(5)),
        2 | 12 => Some(Decimal::from(7)),
        8 => Some(Decimal::ZERO),
        21 => Some(Decimal::from(16)),
        22 => Some(Decimal::from(5)),
        _ => None,
    }
}

/// The name of this rule in [`PostingId::derive`].
const RULE: &str = "cash-closing";

/// The account a non-cash payment type moves to, if any: the rule set's
/// override, else EC card → Geldtransit, credit card → card receivable.
pub fn payment_account(
    chart: &Chart,
    rules: &PostingRules,
    payment_type: PaymentType,
) -> Option<AccountNumber> {
    if let Some(n) = rules.payments.get(&payment_type) {
        return Some(*n);
    }
    match payment_type {
        PaymentType::EcKarte => Some(chart.roles.transit),
        PaymentType::Kreditkarte => Some(chart.roles.card_receivable),
        _ => None,
    }
}

/// The BU key for output VAT on `account`: none without a rate.
fn output_key(
    chart: &Chart,
    account: AccountNumber,
    rate: Option<Decimal>,
) -> Result<Option<u16>, ReviewReason> {
    chart
        .bu_key_for(account, TaxDirection::Output, rate.unwrap_or_default())
        .map_err(|e| ReviewReason::Tax(e.to_string()))
}

/// Proposes the postings of a closing.
pub fn propose(chart: &Chart, rules: &PostingRules, closing: &CashClosing) -> Outcome {
    propose_with(chart, rules, closing, None)
}

/// [`propose`], with the account the owner chose for a difference between
/// sales and payments: it moves out of the Kasse, which then holds what the
/// register counted.
pub fn propose_with(
    chart: &Chart,
    rules: &PostingRules,
    closing: &CashClosing,
    difference_to: Option<AccountNumber>,
) -> Outcome {
    let cash = chart.roles.cash;
    let mut reasons = Vec::new();
    let mut lines: Vec<(AccountNumber, AccountNumber, Decimal, Option<u16>)> = Vec::new();

    // Sales: Kasse an Erlöse.
    for s in &closing.sales_by_vat_rate {
        let rate = dsfinvk_vat_rate(s.vat_key, closing.date);
        if let Some(account) = rules.sales.get(&s.vat_key) {
            match output_key(chart, *account, rate) {
                Ok(bu) => lines.push((cash, *account, s.gross, bu)),
                Err(e) => reasons.push(e),
            }
            continue;
        }
        let Some(rate) = rate else {
            if s.gross.is_zero() {
                continue;
            }
            reasons.push(ReviewReason::CashVatKey { key: s.vat_key });
            continue;
        };
        let Some(revenue) = chart.revenue_account(rate) else {
            reasons.push(ReviewReason::VatRate { rate });
            continue;
        };
        let bu = output_key(chart, revenue, Some(rate)).unwrap_or_else(|e| {
            reasons.push(e);
            None
        });
        lines.push((cash, revenue, s.gross, bu));
    }

    // Other business cases: Kasse against the case's account.
    for case in &closing.other_business_cases {
        if case.gross.is_zero() {
            continue;
        }
        if let Some(account) = rules.business_cases.get(&case.kind) {
            let rate = case.vat_key.and_then(|k| dsfinvk_vat_rate(k, closing.date));
            match output_key(chart, *account, rate) {
                Ok(bu) => lines.push((cash, *account, case.gross, bu)),
                Err(e) => reasons.push(e),
            }
            continue;
        }
        let contra = match case.kind.as_str() {
            "Privatentnahme" => Some(chart.roles.private_withdrawal),
            "Privateinlage" => Some(chart.roles.private_deposit),
            "Geldtransit" => Some(chart.roles.transit),
            _ => None,
        };
        match contra {
            Some(contra) if case.vat_key.is_none_or(|k| k == 5) => {
                lines.push((cash, contra, case.gross, None))
            }
            _ => reasons.push(ReviewReason::BusinessCase {
                kind: case.kind.clone(),
            }),
        }
    }

    // Non-cash payments: out of the Kasse.
    for p in &closing.payments_by_type {
        if p.payment_type == PaymentType::Bar || p.amount.is_zero() {
            continue;
        }
        match payment_account(chart, rules, p.payment_type) {
            Some(account) => lines.push((account, cash, p.amount, None)),
            None => reasons.push(ReviewReason::PaymentType {
                payment_type: p.payment_type,
            }),
        }
    }

    // Balance: sales and movements against payments.
    let sales: Decimal = closing
        .sales_by_vat_rate
        .iter()
        .map(|s| s.gross)
        .sum::<Decimal>()
        + closing
            .other_business_cases
            .iter()
            .map(|c| c.gross)
            .sum::<Decimal>();
    let payments: Decimal = closing.payments_by_type.iter().map(|p| p.amount).sum();
    if sales != payments {
        match difference_to {
            Some(account) => match output_key(chart, account, None) {
                Ok(bu) => lines.push((cash, account, payments - sales, bu)),
                Err(e) => reasons.push(e),
            },
            None => reasons.push(ReviewReason::CashDifference {
                sales,
                payments,
                difference: sales - payments,
            }),
        }
    }

    let document_field_1: String = format!("Z{}", closing.z_number)
        .chars()
        .take(DOCUMENT_FIELD_1_MAX)
        .collect();
    let text: String = format!("Z-Bon {} Kasse {}", closing.z_number, closing.register_id)
        .chars()
        .take(TEXT_MAX)
        .collect();
    let mut postings = Vec::new();
    for (i, (account, contra, signed, bu_key)) in lines.into_iter().enumerate() {
        if signed.is_zero() {
            continue;
        }
        if signed.round_dp(2) != signed {
            reasons.push(ReviewReason::Precision { amount: signed });
        }
        let side = if signed > Decimal::ZERO {
            Side::Soll
        } else {
            Side::Haben
        };
        let mut amount = signed.abs().round_dp(2);
        amount.rescale(2);
        postings.push(Posting {
            id: PostingId::derive(closing.source_document, RULE, i),
            date: closing.date,
            amount,
            side,
            account,
            contra_account: contra,
            bu_key,
            document_field_1: document_field_1.clone(),
            text: text.clone(),
            source_document: closing.source_document,
            reverses: None,
        });
    }
    if postings.is_empty() && reasons.is_empty() {
        reasons.push(ReviewReason::EmptyClosing);
    }

    if reasons.is_empty() {
        Outcome::Proposal(Proposal {
            source_document: closing.source_document,
            postings,
            new_personal_account: None,
        })
    } else {
        Outcome::NeedsReview(Review {
            source_document: closing.source_document,
            reasons,
            draft: postings,
            new_personal_account: None,
        })
    }
}
