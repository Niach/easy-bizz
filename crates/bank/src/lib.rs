//! Transactions of a bank account, read only.
//!
//! - [`statements`]: files the bank gives out (CAMT.053, also as ZIP)
//! - [`merge`]: puts them together, no transaction twice
//! - [`suggest`]: which open invoices a payment seems to pay
//!
//! Nothing here can move money.

#![warn(missing_docs)]

mod camt;
mod matching;
mod merge;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

pub use camt::statements;
pub use matching::{Certainty, Match, OpenInvoice, Part, Why, same_name, suggest, usual_discount};
pub use merge::merge;

/// Why a file was not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Neither a statement nor a ZIP with one.
    #[error("not a bank statement (CAMT.053)")]
    NotAStatement,
    /// Larger than any statement.
    #[error("the file is too large")]
    TooLarge,
    /// A statement that contradicts itself or lacks what it must have.
    #[error("the statement is damaged: {0}")]
    Damaged(String),
}

/// One statement of one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    /// The account, without spaces.
    pub iban: String,
    /// Whose account it is.
    pub owner: Option<String>,
    /// ISO 4217.
    pub currency: String,
    /// The balance after the last transaction, and its day.
    pub balance: Option<(NaiveDate, Decimal)>,
    /// What was booked, in the order of the statement.
    pub transactions: Vec<Transaction>,
}

/// Money that came or went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transaction {
    /// The day the bank booked it.
    pub date: NaiveDate,
    /// Negative when it left the account.
    #[serde(with = "rust_decimal::serde::str")]
    pub amount: Decimal,
    /// ISO 4217.
    pub currency: String,
    /// The other side.
    pub name: Option<String>,
    /// The other side's account, without spaces.
    pub iban: Option<String>,
    /// What it is for, as the payer wrote it.
    pub reference: String,
    /// The bank's word for it: `Kartenzahlung`.
    pub kind: Option<String>,
}
