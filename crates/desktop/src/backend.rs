//! What the screens need from the app core.
//!
//! The shell knows no vault, no ledger and no file format: it calls a
//! [`Backend`] and shows what comes back. Every method runs on a background
//! thread and may take its time. Values are raw (decimals, dates); the
//! surfaces format them.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::format::parse_amount;

/// Something went wrong, said in the user's words: what happened, and if it
/// helps, what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserError {
    pub title: String,
    pub detail: String,
}

impl UserError {
    pub fn new(title: impl Into<String>) -> Self {
        UserError {
            title: title.into(),
            detail: String::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

pub type Result<T> = std::result::Result<T, UserError>;

/// The verdict on a received invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Follows every rule.
    Valid,
    /// A real e-invoice, with rule findings to look at.
    Notes,
    /// Not a valid e-invoice.
    Invalid,
    /// A plain PDF without invoice data.
    NoData,
}

/// One line of the invoice list.
#[derive(Debug, Clone, PartialEq)]
pub struct InvoiceRow {
    pub id: String,
    pub party: String,
    pub number: String,
    pub date: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    pub total: Option<Decimal>,
    pub check: Check,
}

/// The "Neue Rechnung" form.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NewInvoice {
    pub customer: String,
    pub date: NaiveDate,
    pub description: String,
    #[serde(deserialize_with = "decimal")]
    pub net: Decimal,
    /// The VAT rate in percent, as its option's value (`"19"`).
    pub vat: String,
}

/// A month of bookkeeping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Month {
    /// `2027-01`
    pub id: String,
    pub postings: Vec<PostingRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PostingRow {
    pub id: String,
    pub date: NaiveDate,
    pub text: String,
    pub account: String,
    pub contra_account: String,
    pub amount: Decimal,
}

/// The "Einstellungen" form.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    pub company: String,
    pub vat_id: String,
    pub iban: String,
    pub advisor_number: String,
    pub client_number: String,
}

/// The app core as the screens see it.
pub trait Backend: Send + Sync + 'static {
    fn invoices(&self) -> Result<Vec<InvoiceRow>>;
    /// Takes in files; how many invoices came of it.
    fn import(&self, files: &[PathBuf]) -> Result<usize>;
    /// Creates and archives an invoice; its number.
    fn create_invoice(&self, invoice: &NewInvoice) -> Result<String>;
    /// The months with postings, newest first (`2027-01`).
    fn months(&self) -> Result<Vec<String>>;
    fn month(&self, id: &str) -> Result<Month>;
    /// Writes the DATEV files of a month into `folder`; the file written.
    fn export_datev(&self, month: &str, folder: &Path) -> Result<PathBuf>;
    fn settings(&self) -> Result<Settings>;
    fn save_settings(&self, settings: &Settings) -> Result<()>;
}

/// Stands in until the app core is connected: nothing there, and every
/// action says so.
pub struct NotConnected;

impl NotConnected {
    fn refuse<T>() -> Result<T> {
        Err(UserError::new("Das geht in dieser Vorschau noch nicht."))
    }
}

impl Backend for NotConnected {
    fn invoices(&self) -> Result<Vec<InvoiceRow>> {
        Ok(Vec::new())
    }
    fn import(&self, _: &[PathBuf]) -> Result<usize> {
        Self::refuse()
    }
    fn create_invoice(&self, _: &NewInvoice) -> Result<String> {
        Self::refuse()
    }
    fn months(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    fn month(&self, _: &str) -> Result<Month> {
        Ok(Month::default())
    }
    fn export_datev(&self, _: &str, _: &Path) -> Result<PathBuf> {
        Self::refuse()
    }
    fn settings(&self) -> Result<Settings> {
        Ok(Settings::default())
    }
    fn save_settings(&self, _: &Settings) -> Result<()> {
        Self::refuse()
    }
}

/// The amount as it was typed, the German way.
fn decimal<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Decimal, D::Error> {
    let text = String::deserialize(d)?;
    parse_amount(&text).ok_or_else(|| serde::de::Error::custom("not an amount"))
}
