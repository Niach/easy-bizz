//! Postings (Buchungen), the Buchungsstapel per period, and the ledger with
//! its period lock (Festschreibung, GoBD).
//!
//! The types follow the DATEV Buchungsstapel so the EXTF export is
//! a field mapping:
//!
//! | [`Posting`] | DATEV Buchungsstapel |
//! |---|---|
//! | `amount` | Umsatz (ohne Soll/Haben-Kz), always positive |
//! | `side` | Soll/Haben-Kennzeichen, of `account` |
//! | `account` | Konto |
//! | `contra_account` | Gegenkonto (ohne BU-Schlüssel) |
//! | `bu_key` | BU-Schlüssel |
//! | `date` | Belegdatum |
//! | `document_field_1` | Belegfeld 1 |
//! | `text` | Buchungstext |
//! | `source_document` | Beleglink (`BEDI "<GUID>"`) |
//! | `reverses.is_some()` | Generalumkehr (GU) |
//!
//! **GoBD.** Postings are never changed or deleted: [`Ledger`] has no API
//! for it. A correction is a Storno posting ([`Ledger::reverse`]): the same
//! posting with Generalumkehr, dated in an open period. A locked
//! (festgeschrieben) period refuses every new posting, a Storno included.
//! Every posting names the vault document it comes from.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A DATEV account number: a Sachkonto (4 digits in the standard charts) or
/// a personal account (one digit more).
pub type AccountNumber = u32;

/// A BU key (BU-Schlüssel, Steuerschlüssel) as entered in the posting.
pub type BuKey = u16;

/// The longest Belegfeld 1 DATEV accepts.
pub const DOCUMENT_FIELD_1_MAX: usize = 36;
/// The longest Buchungstext DATEV accepts.
pub const TEXT_MAX: usize = 60;

/// The namespace of [`PostingId`]s (UUID v5): ids are derived, not random,
/// so the same proposal from the same document has the same ids.
pub const POSTING_NAMESPACE: Uuid = Uuid::from_u128(0x6a1c_52f0_8f0e_4c55_9c3b_0e5d_19a7_7e01);

/// The stable id of a posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PostingId(pub Uuid);

impl PostingId {
    /// The id of line `line` of the proposal `rule` made from `source`.
    pub fn derive(source: Uuid, rule: &str, line: usize) -> Self {
        let name = format!("{source}/{rule}/{line}");
        PostingId(Uuid::new_v5(&POSTING_NAMESPACE, name.as_bytes()))
    }

    /// The id of the Storno of `original`.
    pub fn storno_of(original: PostingId) -> Self {
        let name = format!("{}/storno", original.0);
        PostingId(Uuid::new_v5(&POSTING_NAMESPACE, name.as_bytes()))
    }
}

impl std::fmt::Display for PostingId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Soll or Haben, of [`Posting::account`]; the contra account takes the
/// other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    /// Soll (debit), DATEV `S`.
    #[serde(rename = "S")]
    Soll,
    /// Haben (credit), DATEV `H`.
    #[serde(rename = "H")]
    Haben,
}

impl Side {
    /// The other side.
    pub fn flip(self) -> Side {
        match self {
            Side::Soll => Side::Haben,
            Side::Haben => Side::Soll,
        }
    }
}

/// One posting (Buchung).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posting {
    /// The stable id.
    pub id: PostingId,
    /// Belegdatum.
    pub date: NaiveDate,
    /// Umsatz in EUR, positive, two decimals.
    pub amount: Decimal,
    /// Soll/Haben of `account`.
    pub side: Side,
    /// Konto.
    pub account: AccountNumber,
    /// Gegenkonto.
    pub contra_account: AccountNumber,
    /// BU-Schlüssel; `None` on automatic accounts and tax-free postings.
    pub bu_key: Option<BuKey>,
    /// Belegfeld 1 (≤ 36 characters): the invoice number, the Z-Bon number.
    pub document_field_1: String,
    /// Buchungstext (≤ 60 characters).
    pub text: String,
    /// The vault document's stable GUID (later the DATEV Beleglink).
    pub source_document: Uuid,
    /// For a Storno posting: the posting it reverses. A Storno is the same
    /// posting with Generalumkehr (DATEV GU = 1).
    pub reverses: Option<PostingId>,
}

/// Why a posting or a ledger operation is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PostingError {
    /// The amount is zero, negative or has more than two decimals.
    #[error("amount {0} must be positive with at most two decimals")]
    Amount(Decimal),
    /// Konto and Gegenkonto are the same.
    #[error("account and contra account are both {0}")]
    SameAccount(AccountNumber),
    /// The posting names no source document.
    #[error("posting has no source document")]
    NoSourceDocument,
    /// Belegfeld 1 is longer than DATEV allows.
    #[error("Belegfeld 1 {0:?} is longer than 36 characters")]
    DocumentField1(String),
    /// The Buchungstext is longer than DATEV allows.
    #[error("Buchungstext is longer than 60 characters")]
    Text,
    /// The period is locked (festgeschrieben).
    #[error("period {0} is locked")]
    Locked(Period),
    /// The posting's date is not in the batch's period.
    #[error("date {date} is not in period {period}")]
    OutsidePeriod {
        /// The posting date.
        date: NaiveDate,
        /// The batch period.
        period: Period,
    },
    /// A posting with this id is already booked.
    #[error("posting {0} is already booked")]
    Duplicate(PostingId),
    /// No posting with this id.
    #[error("posting {0} not found")]
    NotFound(PostingId),
    /// The posting is already reversed.
    #[error("posting {0} is already reversed")]
    AlreadyReversed(PostingId),
    /// A Storno cannot be reversed; book the posting again instead.
    #[error("posting {0} is a Storno and cannot be reversed")]
    ReverseStorno(PostingId),
    /// The account has no counterpart in the other chart.
    #[error("account {0} has no counterpart in the other chart")]
    NoCounterpart(AccountNumber),
    /// The Storno would be dated before the posting it reverses.
    #[error("a Storno cannot be dated before the posting it reverses")]
    StornoBeforeOriginal,
}

impl Posting {
    /// Checks the posting on its own: positive two-decimal amount, two
    /// different accounts, a source document, DATEV field lengths.
    pub fn validate(&self) -> Result<(), PostingError> {
        if self.amount <= Decimal::ZERO || self.amount.round_dp(2) != self.amount {
            return Err(PostingError::Amount(self.amount));
        }
        if self.account == self.contra_account {
            return Err(PostingError::SameAccount(self.account));
        }
        if self.source_document.is_nil() {
            return Err(PostingError::NoSourceDocument);
        }
        if self.document_field_1.chars().count() > DOCUMENT_FIELD_1_MAX {
            return Err(PostingError::DocumentField1(self.document_field_1.clone()));
        }
        if self.text.chars().count() > TEXT_MAX {
            return Err(PostingError::Text);
        }
        Ok(())
    }

    pub(crate) fn renumber(
        &mut self,
        renumber: impl Fn(AccountNumber) -> Option<AccountNumber>,
    ) -> Result<(), PostingError> {
        for n in [&mut self.account, &mut self.contra_account] {
            *n = renumber(*n).ok_or(PostingError::NoCounterpart(*n))?;
        }
        Ok(())
    }

    /// Whether this is a Storno posting.
    pub fn is_storno(&self) -> bool {
        self.reverses.is_some()
    }

    /// The signed effect on `account` (Soll positive, Haben negative; a
    /// Storno counts negative), or zero if the posting does not touch it.
    /// Tax split off by automatic accounts or BU keys is not included.
    pub fn effect_on(&self, account: AccountNumber) -> Decimal {
        let sign = |side: Side| match side {
            Side::Soll => Decimal::ONE,
            Side::Haben => Decimal::NEGATIVE_ONE,
        };
        let gu = if self.is_storno() {
            Decimal::NEGATIVE_ONE
        } else {
            Decimal::ONE
        };
        let mut sum = Decimal::ZERO;
        if self.account == account {
            sum += sign(self.side) * self.amount;
        }
        if self.contra_account == account {
            sum += sign(self.side.flip()) * self.amount;
        }
        sum * gu
    }
}

/// An accounting period: one calendar month (the DATEV Buchungsstapel of a
/// small business is monthly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Period {
    /// The year.
    pub year: i32,
    /// The month, 1–12.
    pub month: u32,
}

impl Period {
    /// The period `month` of `year`.
    ///
    /// # Panics
    /// If `month` is not 1–12.
    pub fn new(year: i32, month: u32) -> Period {
        assert!((1..=12).contains(&month), "month {month} out of range");
        Period { year, month }
    }

    /// The period containing `date`.
    pub fn of(date: NaiveDate) -> Period {
        Period {
            year: date.year(),
            month: date.month(),
        }
    }

    /// The first day.
    pub fn first_day(self) -> NaiveDate {
        NaiveDate::from_ymd_opt(self.year, self.month, 1).expect("valid period")
    }

    /// The last day.
    pub fn last_day(self) -> NaiveDate {
        self.next().first_day().pred_opt().expect("valid period")
    }

    /// The following period.
    pub fn next(self) -> Period {
        if self.month == 12 {
            Period::new(self.year + 1, 1)
        } else {
            Period::new(self.year, self.month + 1)
        }
    }

    /// Every day of the period, in order.
    pub fn days(self) -> impl Iterator<Item = NaiveDate> {
        let last = self.last_day();
        self.first_day().iter_days().take_while(move |d| *d <= last)
    }

    /// Whether `date` is in the period.
    pub fn contains(self, date: NaiveDate) -> bool {
        Period::of(date) == self
    }
}

impl std::fmt::Display for Period {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

/// The Buchungsstapel of one period: its postings in booking order and its
/// lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Buchungsstapel {
    period: Period,
    postings: Vec<Posting>,
    locked_at: Option<NaiveDateTime>,
}

impl Buchungsstapel {
    /// An empty, open batch for `period`.
    pub fn new(period: Period) -> Self {
        Buchungsstapel {
            period,
            postings: Vec::new(),
            locked_at: None,
        }
    }

    /// The period (Datum vom / Datum bis of the DATEV header).
    pub fn period(&self) -> Period {
        self.period
    }

    /// The postings, in booking order.
    pub fn postings(&self) -> &[Posting] {
        &self.postings
    }

    /// When the batch was locked (festgeschrieben), if it is.
    pub fn locked_at(&self) -> Option<NaiveDateTime> {
        self.locked_at
    }

    /// Whether the batch is locked (DATEV Festschreibung = 1).
    pub fn is_locked(&self) -> bool {
        self.locked_at.is_some()
    }

    fn push(&mut self, posting: Posting) -> Result<PostingId, PostingError> {
        if self.is_locked() {
            return Err(PostingError::Locked(self.period));
        }
        if !self.period.contains(posting.date) {
            return Err(PostingError::OutsidePeriod {
                date: posting.date,
                period: self.period,
            });
        }
        posting.validate()?;
        let id = posting.id;
        self.postings.push(posting);
        Ok(id)
    }
}

/// The books: one [`Buchungsstapel`] per period. Serialized as the list of
/// its batches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<Buchungsstapel>", into = "Vec<Buchungsstapel>")]
pub struct Ledger {
    batches: BTreeMap<Period, Buchungsstapel>,
    ids: BTreeSet<PostingId>,
}

impl From<Vec<Buchungsstapel>> for Ledger {
    fn from(batches: Vec<Buchungsstapel>) -> Self {
        Ledger::from_batches(batches)
    }
}

impl From<Ledger> for Vec<Buchungsstapel> {
    fn from(ledger: Ledger) -> Self {
        ledger.batches.into_values().collect()
    }
}

impl Ledger {
    /// An empty ledger.
    pub fn new() -> Self {
        Ledger::default()
    }

    /// Rebuilds a ledger from stored batches.
    pub fn from_batches(batches: impl IntoIterator<Item = Buchungsstapel>) -> Self {
        let batches: BTreeMap<_, _> = batches.into_iter().map(|b| (b.period, b)).collect();
        let ids = batches
            .values()
            .flat_map(|b| b.postings.iter().map(|p| p.id))
            .collect();
        Ledger { batches, ids }
    }

    /// The batch of `period`, if any posting or lock exists for it.
    pub fn batch(&self, period: Period) -> Option<&Buchungsstapel> {
        self.batches.get(&period)
    }

    /// All batches, oldest first.
    pub fn batches(&self) -> impl Iterator<Item = &Buchungsstapel> {
        self.batches.values()
    }

    /// Every posting, oldest period first.
    pub fn postings(&self) -> impl Iterator<Item = &Posting> {
        self.batches.values().flat_map(|b| b.postings.iter())
    }

    /// Whether `period` is locked.
    pub fn is_locked(&self, period: Period) -> bool {
        self.batches.get(&period).is_some_and(|b| b.is_locked())
    }

    /// Books `posting` into the batch of its date. Refused when the period is
    /// locked, the id is already booked or the posting is invalid.
    pub fn post(&mut self, posting: Posting) -> Result<PostingId, PostingError> {
        if self.ids.contains(&posting.id) {
            return Err(PostingError::Duplicate(posting.id));
        }
        if let Some(original) = posting.reverses {
            self.check_reversible(original)?;
        }
        let period = Period::of(posting.date);
        let id = self
            .batches
            .entry(period)
            .or_insert_with(|| Buchungsstapel::new(period))
            .push(posting)?;
        self.ids.insert(id);
        Ok(id)
    }

    /// Books every posting, all or nothing.
    pub fn post_all(&mut self, postings: Vec<Posting>) -> Result<Vec<PostingId>, PostingError> {
        let mut trial = self.clone();
        let ids = postings
            .into_iter()
            .map(|p| trial.post(p))
            .collect::<Result<Vec<_>, _>>()?;
        *self = trial;
        Ok(ids)
    }

    /// The posting `id`.
    pub fn get(&self, id: PostingId) -> Option<&Posting> {
        self.postings().find(|p| p.id == id)
    }

    fn check_reversible(&self, original: PostingId) -> Result<&Posting, PostingError> {
        let posting = self.get(original).ok_or(PostingError::NotFound(original))?;
        if posting.is_storno() {
            return Err(PostingError::ReverseStorno(original));
        }
        if self.postings().any(|p| p.reverses == Some(original)) {
            return Err(PostingError::AlreadyReversed(original));
        }
        Ok(posting)
    }

    /// Reverses posting `id` with a Storno dated `date` (in an open period,
    /// not before the original): the same accounts, side, amount and BU key
    /// with Generalumkehr. Returns the Storno's id.
    pub fn reverse(&mut self, id: PostingId, date: NaiveDate) -> Result<PostingId, PostingError> {
        let original = self.check_reversible(id)?;
        if date < original.date {
            return Err(PostingError::StornoBeforeOriginal);
        }
        let mut text = format!("Storno {}", original.text);
        if text.chars().count() > TEXT_MAX {
            text = text.chars().take(TEXT_MAX).collect();
        }
        let storno = Posting {
            id: PostingId::storno_of(id),
            date,
            reverses: Some(id),
            text,
            ..original.clone()
        };
        self.post(storno)
    }

    /// Whether any period is locked.
    pub fn has_lock(&self) -> bool {
        self.batches.values().any(Buchungsstapel::is_locked)
    }

    /// Gives every posting the accounts `renumber` names, all or nothing. For
    /// a change of the chart, so only while no period is locked.
    pub fn renumber(
        &mut self,
        renumber: impl Fn(AccountNumber) -> Option<AccountNumber>,
    ) -> Result<(), PostingError> {
        if let Some(batch) = self.batches.values().find(|b| b.is_locked()) {
            return Err(PostingError::Locked(batch.period));
        }
        let mut trial = self.clone();
        for p in trial.batches.values_mut().flat_map(|b| &mut b.postings) {
            p.renumber(&renumber)?;
        }
        *self = trial;
        Ok(())
    }

    /// Locks (festschreibt) `period` at `at`. From then on the batch refuses
    /// every posting. Locking is final; locking a locked period is a no-op
    /// that keeps the first time.
    pub fn lock(&mut self, period: Period, at: NaiveDateTime) {
        let batch = self
            .batches
            .entry(period)
            .or_insert_with(|| Buchungsstapel::new(period));
        batch.locked_at.get_or_insert(at);
    }

    /// The balance of `account` over all postings up to and including
    /// `until` (Soll positive). Tax split off by automatic accounts and BU
    /// keys is not included.
    pub fn balance(&self, account: AccountNumber, until: NaiveDate) -> Decimal {
        self.postings()
            .filter(|p| p.date <= until)
            .map(|p| p.effect_on(account))
            .sum()
    }
}
