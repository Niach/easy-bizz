//! The rule set behind posting proposals, and what a proposal returns.
//!
//! A proposal is either a [`Proposal`] (the rules were sure) or a
//! [`Review`] (something was uncertain: it goes to the owner's inbox with
//! its reasons and, where possible, a draft to start from). Nothing is
//! booked by a proposal; booking is [`crate::Ledger::post_all`].

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cash::PaymentType;
use crate::parties::{PartyKey, PersonalAccount};
#[cfg(feature = "intake")]
use crate::posting::PostingError;
use crate::posting::{AccountNumber, Posting};

/// The owner's posting rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostingRules {
    /// Supplier → account. A supplier without a rule is proposed onto
    /// Wareneingang and sent to review.
    pub suppliers: Vec<SupplierRule>,
    /// Payment type → account, overriding the chart's defaults
    /// ([`crate::cash`] lists them).
    pub payments: BTreeMap<PaymentType, AccountNumber>,
    /// Business case of a closing (GV_TYP) → account, before the defaults of
    /// [`crate::cash`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub business_cases: BTreeMap<String, AccountNumber>,
    /// VAT key of a closing's sales (UST_SCHLUESSEL) → revenue account, for
    /// the keys without one in the chart.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sales: BTreeMap<u16, AccountNumber>,
    /// The revenue account of a Kleinunternehmer (§ 19 UStG): outgoing
    /// invoices of VAT category `E` are booked there. `None`: a tax-free
    /// outgoing invoice goes to review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub small_business_revenue: Option<AccountNumber>,
}

/// Where a supplier's invoices go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplierRule {
    /// The supplier.
    pub supplier: PartyKey,
    /// The account.
    pub account: SupplierAccount,
}

/// The expense side of a supplier's invoices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupplierAccount {
    /// Wareneingang at the invoice's VAT rate (the chart's goods accounts,
    /// automatic: no BU key).
    Goods,
    /// One fixed account (e.g. Bürobedarf); the BU key follows the rate.
    Account(AccountNumber),
}

impl PostingRules {
    /// The rule for `supplier`.
    pub fn supplier(&self, supplier: &PartyKey) -> Option<SupplierAccount> {
        self.suppliers
            .iter()
            .find(|r| &r.supplier == supplier)
            .map(|r| r.account)
    }

    /// Gives every rule the account `renumber` names, for a change of the
    /// chart.
    #[cfg(feature = "intake")]
    pub(crate) fn renumber(
        &mut self,
        renumber: impl Fn(AccountNumber) -> Option<AccountNumber>,
    ) -> Result<(), PostingError> {
        let suppliers = self.suppliers.iter_mut();
        let fixed = suppliers.filter_map(|r| match &mut r.account {
            SupplierAccount::Goods => None,
            SupplierAccount::Account(n) => Some(n),
        });
        let accounts = fixed
            .chain(self.payments.values_mut())
            .chain(self.business_cases.values_mut())
            .chain(self.sales.values_mut())
            .chain(&mut self.small_business_revenue);
        for n in accounts {
            *n = renumber(*n).ok_or(PostingError::NoCounterpart(*n))?;
        }
        Ok(())
    }
}

/// The result of a posting proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// The rules were sure: book these postings.
    Proposal(Proposal),
    /// Something is uncertain: the owner decides.
    NeedsReview(Review),
}

impl Outcome {
    /// The postings: the proposal's, or the review's draft.
    pub fn postings(&self) -> &[Posting] {
        match self {
            Outcome::Proposal(p) => &p.postings,
            Outcome::NeedsReview(r) => &r.draft,
        }
    }

    /// The review reasons (empty for a proposal).
    pub fn reasons(&self) -> &[ReviewReason] {
        match self {
            Outcome::Proposal(_) => &[],
            Outcome::NeedsReview(r) => &r.reasons,
        }
    }

    /// Whether the outcome is a sure proposal.
    pub fn is_proposal(&self) -> bool {
        matches!(self, Outcome::Proposal(_))
    }
}

/// Postings the rules are sure of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// The vault document.
    pub source_document: Uuid,
    /// The postings, one per VAT rate (invoice) or per line of the closing.
    pub postings: Vec<Posting>,
    /// The personal account the proposal assigned, if it is new (for the
    /// Debitoren/Kreditoren master data).
    pub new_personal_account: Option<PersonalAccount>,
}

/// An item for the owner's inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// The vault document.
    pub source_document: Uuid,
    /// Why the rules were not sure. Never empty.
    pub reasons: Vec<ReviewReason>,
    /// A draft to start from (may be empty).
    pub draft: Vec<Posting>,
    /// The personal account the draft assigned, if it is new.
    pub new_personal_account: Option<PersonalAccount>,
}

/// Why a proposal needs the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ReviewReason {
    /// The invoice is not in EUR.
    #[error("the invoice currency is {currency}, not EUR")]
    ForeignCurrency {
        /// BT-5.
        currency: String,
    },
    /// The invoice type is not a plain invoice or credit note.
    #[error("invoice type code {type_code} needs a manual posting")]
    InvoiceType {
        /// BT-3.
        type_code: String,
    },
    /// The invoice has no VAT breakdown.
    #[error("the invoice has no VAT breakdown")]
    NoVatBreakdown,
    /// The supplier has no rule yet; the draft uses Wareneingang.
    #[error("no rule for supplier {name} yet; the draft books Wareneingang")]
    UnknownSupplier {
        /// The supplier's key.
        supplier: PartyKey,
        /// The supplier's name.
        name: String,
    },
    /// A VAT category the rules do not book (reverse charge, intra-EU,
    /// export, not subject to VAT, …).
    #[error("VAT category {category} needs a manual posting")]
    VatCategory {
        /// UNCL 5305 code.
        category: String,
    },
    /// A VAT rate the chart has no account for.
    #[error("no account for VAT rate {rate} %")]
    VatRate {
        /// The rate.
        rate: Decimal,
    },
    /// A tax-free line: which tax-free account it needs depends on the
    /// exemption.
    #[error("tax-free amount ({category}): check the exemption and the account")]
    TaxFree {
        /// UNCL 5305 code.
        category: String,
        /// BT-120 exemption reason.
        reason: Option<String>,
    },
    /// The invoice's VAT differs from what DATEV's automatic computes from
    /// the gross amount.
    #[error("VAT {rate} %: invoice says {invoice}, DATEV computes {computed}")]
    TaxRounding {
        /// The rate.
        rate: Decimal,
        /// BT-117.
        invoice: Decimal,
        /// Gross × rate / (100 + rate), rounded.
        computed: Decimal,
    },
    /// The VAT breakdown does not add up to the invoice total.
    #[error("VAT breakdown adds up to {breakdown}, invoice total is {total}")]
    Totals {
        /// Sum of taxable + tax amounts.
        breakdown: Decimal,
        /// BT-112.
        total: Decimal,
    },
    /// Prepayments (Abschläge, Anzahlungen) were made: they need clearing.
    #[error("prepaid amount {amount} needs clearing against the prepayments")]
    Prepaid {
        /// BT-113.
        amount: Decimal,
    },
    /// An amount has more than two decimals.
    #[error("amount {amount} has more than two decimals")]
    Precision {
        /// The amount.
        amount: Decimal,
    },
    /// The document number does not fit Belegfeld 1; the draft truncates.
    #[error("document number {number:?} is longer than Belegfeld 1 allows")]
    DocumentNumber {
        /// The full number.
        number: String,
    },
    /// The automatic or tax key of an account does not fit.
    #[error("{0}")]
    Tax(String),
    /// No personal account is free.
    #[error("no free personal account number left")]
    PersonalAccounts,
    /// A closing's sales and payments differ.
    #[error("sales {sales} and payments {payments} differ by {difference}")]
    CashDifference {
        /// Sales plus movements.
        sales: Decimal,
        /// Payments.
        payments: Decimal,
        /// Sales minus payments.
        difference: Decimal,
    },
    /// A DSFinV-K VAT key the rules do not book.
    #[error("DSFinV-K VAT key {key} needs a manual posting")]
    CashVatKey {
        /// UST_SCHLUESSEL.
        key: u16,
    },
    /// A payment type without an account.
    #[error("payment type {payment_type:?} has no account")]
    PaymentType {
        /// ZAHLART_TYP.
        payment_type: PaymentType,
    },
    /// A DSFinV-K business case the rules do not book.
    #[error("business case {kind} needs a manual posting")]
    BusinessCase {
        /// GV_TYP.
        kind: String,
    },
    /// The closing has nothing to book.
    #[error("the closing has no sales and no payments")]
    EmptyClosing,
    /// The ledger refused the proposal (its period is locked).
    #[error("not booked: {message}")]
    Refused {
        /// The ledger's error.
        message: String,
    },
    /// The document could not be read for a proposal.
    #[error("{message}")]
    Unreadable {
        /// What failed.
        message: String,
    },
}
