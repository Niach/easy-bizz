//! The bank account, read only: its transactions, and which of them pay
//! which invoices.
//!
//! Suggestions count nothing. What the owner confirms makes an invoice paid,
//! in part or in full. It books nothing: the tax adviser books the account.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use bank::Statement;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vault::{FieldValue, Sha256};

pub use bank::{Certainty, Match, OpenInvoice, Part, Transaction, Why, same_name, usual_discount};

use crate::error::{Error, Result};
use crate::online::Kept;
use crate::view::{Direction, InvoiceId, InvoiceKind, InvoiceRow, Status};
use crate::workspace::Workspace;

/// The largest statement file that is taken in.
const MAX_FILE: u64 = 64 << 20;
/// So many files of a folder at a time; the rest comes the next time.
const MAX_FILES: usize = 500;

/// A transaction's stable id.
pub type PaymentId = Uuid;

/// What the workspace knows of the owner's bank accounts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Bank {
    /// The accesses to online banking.
    pub(crate) logins: Vec<Kept>,
    accounts: Vec<Account>,
    payments: Vec<Payment>,
    /// Partners whose payments never belong to an invoice: an IBAN, or a
    /// name where there is none.
    others: BTreeSet<String>,
    /// Where statement files appear, and which were read.
    folder: Option<PathBuf>,
    seen: BTreeSet<String>,
    /// Accounts the owner does not want here: files of the folder that
    /// belong to them are passed over.
    pub(crate) declined: BTreeSet<String>,
}

/// One account of the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// Without spaces.
    pub iban: String,
    /// Whose it is, as the bank writes it.
    pub owner: Option<String>,
    /// ISO 4217.
    pub currency: String,
    /// The last balance known, and its day.
    pub balance: Option<(NaiveDate, Decimal)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Payment {
    id: PaymentId,
    account: String,
    transaction: Transaction,
    #[serde(default)]
    settled: Option<Settled>,
}

/// What the owner said about a payment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Settled {
    Invoices(Vec<Part<InvoiceId>>),
    /// Rent, fees, the card terminal: no invoice here.
    Other,
}

/// Where a payment stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentState {
    /// The owner has not said yet; perhaps there is a suggestion.
    Open(Option<Match<InvoiceId>>),
    /// It pays these.
    Invoices(Vec<Part<InvoiceId>>),
    /// It belongs to no invoice.
    Other,
}

/// A transaction as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentRow {
    /// Its id.
    pub id: PaymentId,
    /// The own account.
    pub account: String,
    /// What the bank says.
    pub transaction: Transaction,
    /// Where it stands.
    pub state: PaymentState,
}

/// What an import of statements brought.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementImport {
    /// Transactions that were not there.
    pub new: usize,
    /// Transactions that were.
    pub known: usize,
    /// Accounts seen for the first time. Nothing of them is taken in until
    /// the owner says that they belong here.
    pub accounts: Vec<Account>,
    /// The files that could not be read: name and why, in German.
    pub problems: Vec<(String, String)>,
}

/// A payment of an invoice, for its page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaidBy {
    /// The transaction's id.
    pub payment: PaymentId,
    /// The own account.
    pub account: String,
    /// What the bank says of it.
    pub transaction: Transaction,
    /// What it pays of this invoice, never negative.
    #[serde(with = "rust_decimal::serde::float")]
    pub amount: Decimal,
    /// The cash discount that was taken, never negative.
    #[serde(with = "rust_decimal::serde::float")]
    pub discount: Decimal,
}

fn german(e: &bank::Error) -> &'static str {
    match e {
        bank::Error::NotAStatement => {
            "Das ist kein Kontoauszug im Format CAMT.053. Bitte beim Online-Banking dieses Format wählen."
        }
        bank::Error::TooLarge => "Die Datei ist zu groß für einen Kontoauszug.",
        bank::Error::Damaged(_) => {
            "Der Kontoauszug ist beschädigt oder unvollständig. Bitte noch einmal herunterladen."
        }
    }
}

fn refused(text: &str) -> Error {
    Error::Refused(text.into())
}

/// By what a partner is known: the account, or else the name.
fn partner(t: &Transaction) -> Option<String> {
    let name = || t.name.as_ref().map(|n| n.trim().to_lowercase());
    t.iban.clone().or_else(name).filter(|p| !p.is_empty())
}

impl Bank {
    fn paid_by(&self, invoice: InvoiceId) -> Vec<PaidBy> {
        let mut all = Vec::new();
        for p in &self.payments {
            let Some(Settled::Invoices(parts)) = &p.settled else {
                continue;
            };
            all.extend(parts.iter().filter(|x| x.id == invoice).map(|x| PaidBy {
                payment: p.id,
                account: p.account.clone(),
                transaction: p.transaction.clone(),
                amount: x.amount.abs(),
                discount: x.discount.abs(),
            }));
        }
        all.sort_by_key(|p| p.transaction.date);
        all
    }

    /// The last day something is known of for an account.
    pub(crate) fn last_day(&self, iban: &str) -> Option<NaiveDate> {
        let account = self.accounts.iter().find(|a| a.iban == iban)?;
        let paid = self.payments.iter().filter(|p| p.account == iban);
        let days = paid.map(|p| p.transaction.date);
        days.chain(account.balance.map(|(day, _)| day)).max()
    }

    pub(crate) fn add(&mut self, statement: Statement) -> (usize, usize) {
        let account = match self.accounts.iter_mut().find(|a| a.iban == statement.iban) {
            Some(known) => known,
            None => {
                self.accounts.push(Account {
                    iban: statement.iban.clone(),
                    owner: None,
                    currency: statement.currency.clone(),
                    balance: None,
                });
                self.accounts.last_mut().expect("just added")
            }
        };
        account.owner = statement.owner.or(account.owner.take());
        let newer = |(day, _): &(NaiveDate, Decimal)| {
            account.balance.is_none_or(|(before, _)| before <= *day)
        };
        if let Some(balance) = statement.balance.filter(newer) {
            account.balance = Some(balance);
        }
        let iban = &statement.iban;
        let there = self.payments.iter().filter(|p| p.account == *iban);
        let all = statement.transactions.len();
        let new = bank::merge(there.map(|p| &p.transaction), statement.transactions);
        let counts = (new.len(), all - new.len());
        for transaction in new {
            let other = partner(&transaction).is_some_and(|p| self.others.contains(&p));
            self.payments.push(Payment {
                id: Uuid::new_v4(),
                account: iban.clone(),
                transaction,
                settled: other.then_some(Settled::Other),
            });
        }
        counts
    }
}

impl StatementImport {
    fn asks(&mut self, statement: &Statement) {
        if self.accounts.iter().all(|a| a.iban != statement.iban) {
            self.accounts.push(Account {
                iban: statement.iban.clone(),
                owner: statement.owner.clone(),
                currency: statement.currency.clone(),
                balance: statement.balance,
            });
        }
    }
}

impl Workspace {
    /// There is an account, or something that was settled with one.
    #[must_use]
    pub fn has_bank(&self) -> bool {
        !self.bank.accounts.is_empty() || !self.bank.payments.is_empty()
    }

    /// The bank accounts there are transactions of.
    #[must_use]
    pub fn bank_accounts(&self) -> &[Account] {
        &self.bank.accounts
    }

    /// Takes in statement files (CAMT.053, also as ZIP), all or nothing for
    /// each. Transactions that are there already are not added again. An
    /// account that is not known is only reported, unless it is in `accept`.
    pub fn import_statements(
        &mut self,
        files: &[(String, Vec<u8>)],
        accept: &[String],
    ) -> Result<StatementImport> {
        let mut bank = self.bank.clone();
        let mut done = StatementImport::default();
        for (name, bytes) in files {
            match bank::statements(bytes) {
                Ok(statements) => {
                    for statement in statements {
                        let known = bank.accounts.iter().any(|a| a.iban == statement.iban);
                        if !known && !accept.contains(&statement.iban) {
                            done.asks(&statement);
                            continue;
                        }
                        // What the folder has of it was passed over.
                        if bank.declined.remove(&statement.iban) {
                            bank.seen.clear();
                        }
                        let (new, known) = bank.add(statement);
                        done.new += new;
                        done.known += known;
                    }
                }
                Err(e) => done.problems.push((name.clone(), german(&e).into())),
            }
        }
        self.keep_bank(bank)?;
        Ok(done)
    }

    /// The folder statement files are taken from.
    #[must_use]
    pub fn statement_folder(&self) -> Option<&Path> {
        self.bank.folder.as_deref()
    }

    /// Takes statement files from `folder` from now on; `None` stops it.
    pub fn set_statement_folder(&mut self, folder: Option<PathBuf>) -> Result<()> {
        if folder.as_ref().is_some_and(|f| !f.is_dir()) {
            return Err(refused("Diesen Ordner gibt es nicht."));
        }
        let mut bank = self.bank.clone();
        bank.folder = folder;
        self.keep_bank(bank)
    }

    /// Takes in what is new in the folder. The files stay where they are;
    /// others than statements are passed over. For `accept` see
    /// [`Workspace::import_statements`].
    pub fn read_statement_folder(&mut self, accept: &[String]) -> Result<StatementImport> {
        let Some(folder) = self.bank.folder.clone() else {
            return Ok(StatementImport::default());
        };
        let listed = std::fs::read_dir(&folder)
            .map_err(|_| refused("Der Ordner mit den Kontoauszügen ist nicht erreichbar."))?;
        let mut found = Vec::new();
        for file in listed.flatten() {
            let path = file.path();
            let kind = path.extension().and_then(|e| e.to_str());
            let kind = kind.unwrap_or("").to_lowercase();
            let Ok(about) = file.metadata() else { continue };
            if !["xml", "zip"].contains(&kind.as_str())
                || !about.is_file()
                || about.len() > MAX_FILE
            {
                continue;
            }
            // Cheap to compare, so a folder full of old files costs nothing.
            let changed = about.modified().ok();
            let changed = changed.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            let name = file.file_name().to_string_lossy().into_owned();
            let mark = format!(
                "{name}\n{}\n{}",
                about.len(),
                changed.unwrap_or_default().as_millis()
            );
            let mark = Sha256::of(mark.as_bytes()).hex();
            if !self.bank.seen.contains(&mark) {
                found.push((name, path, mark));
            }
        }
        found.sort();
        let mut done = StatementImport::default();
        let mut seen = Vec::new();
        for (name, path, mark) in found.into_iter().take(MAX_FILES) {
            // Still being written, or locked: the next time.
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bank::statements(&bytes) == Err(bank::Error::NotAStatement) {
                seen.push(mark);
                continue;
            }
            let mut one = self.import_statements(&[(name, bytes)], accept)?;
            let declined = &self.bank.declined;
            one.accounts.retain(|a| !declined.contains(&a.iban));
            // Read again once the owner has said whose account it is.
            if one.accounts.is_empty() {
                seen.push(mark);
            }
            for account in one.accounts {
                if done.accounts.iter().all(|a| a.iban != account.iban) {
                    done.accounts.push(account);
                }
            }
            done.new += one.new;
            done.known += one.known;
            done.problems.extend(one.problems);
        }
        if !seen.is_empty() && self.bank.folder.as_ref() == Some(&folder) {
            let mut bank = self.bank.clone();
            bank.seen.extend(seen);
            self.keep_bank(bank)?;
        }
        Ok(done)
    }

    /// Files of the folder that belong to this account are passed over from
    /// now on.
    pub fn decline_account(&mut self, iban: &str) -> Result<()> {
        let mut bank = self.bank.clone();
        bank.declined.insert(iban.into());
        self.keep_bank(bank)
    }

    /// Takes an account off the list, with its payments that are open. What
    /// was settled stays, so paid invoices stay paid.
    pub fn remove_account(&mut self, iban: &str) -> Result<()> {
        let mut bank = self.bank.clone();
        bank.accounts.retain(|a| a.iban != iban);
        bank.payments
            .retain(|p| p.account != iban || p.settled.is_some());
        bank.declined.insert(iban.into());
        for login in &mut bank.logins {
            login.accounts.retain(|a| a != iban);
        }
        self.keep_bank(bank)?;
        self.drop_empty_logins()
    }

    /// All transactions, the newest first, with a suggestion for those that
    /// are open. No invoice is suggested twice.
    #[must_use]
    pub fn payments(&self) -> Vec<PaymentRow> {
        let mut suggested = self.suggestions();
        let mut rows: Vec<PaymentRow> = self
            .bank
            .payments
            .iter()
            .map(|p| PaymentRow {
                id: p.id,
                account: p.account.clone(),
                transaction: p.transaction.clone(),
                state: match &p.settled {
                    None => PaymentState::Open(suggested.remove(&p.id)),
                    Some(Settled::Invoices(parts)) => PaymentState::Invoices(parts.clone()),
                    Some(Settled::Other) => PaymentState::Other,
                },
            })
            .collect();
        // Stable: those of one day stay in the order of the statement.
        rows.sort_by_key(|r| std::cmp::Reverse(r.transaction.date));
        rows
    }

    /// The certain ones choose first, then the oldest.
    fn suggestions(&self) -> HashMap<PaymentId, Match<InvoiceId>> {
        let mut waiting: Vec<&Payment> = self.bank.payments.iter().collect();
        waiting.retain(|p| p.settled.is_none());
        waiting.sort_by_key(|p| p.transaction.date);
        let mut open = match waiting.is_empty() {
            true => Vec::new(),
            false => self.to_settle(),
        };
        // Two that name the same invoice: one of them is something else.
        let mut named: HashMap<InvoiceId, usize> = HashMap::new();
        for p in &waiting {
            if let Some(m) = bank::suggest(&p.transaction, &open)
                && m.certainty == Certainty::Certain
            {
                m.parts
                    .iter()
                    .for_each(|part| *named.entry(part.id).or_default() += 1);
            }
        }
        let mut found = HashMap::new();
        for wanted in [Certainty::Certain, Certainty::Check] {
            for p in &waiting {
                if open.is_empty() || found.contains_key(&p.id) {
                    continue;
                }
                let Some(mut m) = bank::suggest(&p.transaction, &open) else {
                    continue;
                };
                if m.parts.iter().any(|part| named.get(&part.id) > Some(&1)) {
                    m.certainty = Certainty::Check;
                }
                if m.certainty == wanted {
                    open.retain(|i| m.parts.iter().all(|part| part.id != i.id));
                    found.insert(p.id, m);
                }
            }
        }
        found
    }

    /// What the payment can be put to: what waits for money, and what it was
    /// put to already.
    pub fn to_settle_with(&mut self, payment: PaymentId) -> Result<Vec<OpenInvoice<InvoiceId>>> {
        let index = position(&self.bank, payment)?;
        let settled = self.bank.payments[index].settled.take();
        let open = self.to_settle();
        self.bank.payments[index].settled = settled;
        Ok(open)
    }

    /// Every invoice and credit note that waits for money.
    #[must_use]
    pub fn to_settle(&self) -> Vec<OpenInvoice<InvoiceId>> {
        // Whoever paid before pays from the same account again.
        let mut accounts: HashMap<String, String> = HashMap::new();
        for p in &self.bank.payments {
            let (Some(Settled::Invoices(parts)), Some(iban)) = (&p.settled, &p.transaction.iban)
            else {
                continue;
            };
            for part in parts {
                if let Some(name) = self.row_of(part.id).and_then(|r| r.partner) {
                    accounts.insert(name, iban.clone());
                }
            }
        }
        let books = self.accounting.books();
        let mut open = Vec::new();
        for d in self.vault().documents() {
            let Some(row) = self.row(d, &books) else {
                continue;
            };
            let (Some(rest), Some(number)) = (rest_on_account(&row), row.number.clone()) else {
                continue;
            };
            let name = row.partner.clone().unwrap_or_default();
            let iban = match d.fields.get("seller_iban") {
                Some(FieldValue::Iban(iban)) if row.direction == Direction::Incoming => {
                    Some(iban.replace(' ', ""))
                }
                _ => accounts.get(&name).cloned(),
            };
            open.push(OpenInvoice {
                id: row.id,
                amount: rest,
                number,
                date: row.day(),
                name,
                iban,
            });
        }
        open
    }

    fn row_of(&self, id: InvoiceId) -> Option<InvoiceRow> {
        let d = self.document(id).ok()?;
        self.row(d, &self.accounting.books())
    }

    /// The payment pays these invoices: the owner has confirmed it. All that
    /// was said about it before is gone.
    pub fn settle(&mut self, payment: PaymentId, parts: Vec<Part<InvoiceId>>) -> Result<()> {
        let mut bank = self.bank.clone();
        let index = position(&bank, payment)?;
        bank.payments[index].settled = None;
        let before = std::mem::replace(&mut self.bank, bank);
        let checked = self.check_parts(index, &parts);
        let mut bank = std::mem::replace(&mut self.bank, before);
        checked?;
        bank.payments[index].settled = Some(Settled::Invoices(parts));
        self.keep_bank(bank)
    }

    fn check_parts(&self, index: usize, parts: &[Part<InvoiceId>]) -> Result<()> {
        let Transaction {
            amount, currency, ..
        } = &self.bank.payments[index].transaction;
        if currency != "EUR" {
            return Err(refused(
                "Nur Zahlungen in Euro lassen sich Rechnungen zuordnen.",
            ));
        }
        if parts.is_empty() {
            return Err(refused("Bitte eine Rechnung auswählen."));
        }
        let mut seen = BTreeSet::new();
        for part in parts {
            let row = self.row_of(part.id).ok_or(Error::NoInvoice)?;
            let Some(rest) = rest_on_account(&row).filter(|_| seen.insert(part.id)) else {
                return Err(refused(
                    "Eine der Rechnungen ist schon bezahlt. Bitte die Auswahl prüfen.",
                ));
            };
            let settles = part.amount + part.discount;
            let same_way =
                |a: Decimal| a.is_zero() || a.is_sign_negative() == rest.is_sign_negative();
            if part.amount.is_zero()
                || !same_way(part.amount)
                || !same_way(part.discount)
                || settles.abs() > rest.abs()
            {
                return Err(refused(
                    "Einer Rechnung ist mehr zugeordnet, als bei ihr offen ist.",
                ));
            }
        }
        let sum: Decimal = parts.iter().map(|p| p.amount).sum();
        // Less is allowed: somebody paid too much.
        if sum.is_zero()
            || sum.is_sign_negative() != amount.is_sign_negative()
            || sum.abs() > amount.abs()
        {
            return Err(refused(
                "Die Rechnungen ergeben zusammen mehr als die Zahlung.",
            ));
        }
        Ok(())
    }

    /// Confirms suggestions as they were on show. If one of them is another
    /// by now, none is kept.
    pub fn settle_as_suggested(
        &mut self,
        shown: &[(PaymentId, Vec<Part<InvoiceId>>)],
    ) -> Result<()> {
        let mut suggested = self.suggestions();
        let mut bank = self.bank.clone();
        for (id, parts) in shown {
            let now = suggested.remove(id).map(|m| m.parts);
            if now.as_ref() != Some(parts) {
                return Err(refused(
                    "Die Vorschläge haben sich geändert. Bitte noch einmal prüfen.",
                ));
            }
            let index = position(&bank, *id)?;
            bank.payments[index].settled = Some(Settled::Invoices(parts.clone()));
        }
        self.keep_bank(bank)
    }

    /// The payment belongs to no invoice. With `always` the same goes for
    /// all payments of this partner that are open, and for later ones.
    /// Returns how many payments it was.
    pub fn settle_as_other(&mut self, payment: PaymentId, always: bool) -> Result<usize> {
        let mut bank = self.bank.clone();
        let index = position(&bank, payment)?;
        bank.payments[index].settled = Some(Settled::Other);
        let mut done = 1;
        let who = partner(&bank.payments[index].transaction).filter(|_| always);
        if let Some(who) = who {
            for p in &mut bank.payments {
                if p.settled.is_none() && partner(&p.transaction).as_ref() == Some(&who) {
                    p.settled = Some(Settled::Other);
                    done += 1;
                }
            }
            bank.others.insert(who);
        }
        self.keep_bank(bank)?;
        Ok(done)
    }

    /// Takes back what was said about a payment. Its invoices are open
    /// again, and its partner is no longer passed over.
    pub fn unsettle(&mut self, payment: PaymentId) -> Result<()> {
        let mut bank = self.bank.clone();
        let index = position(&bank, payment)?;
        let p = &mut bank.payments[index];
        if p.settled.take() == Some(Settled::Other)
            && let Some(who) = partner(&p.transaction)
        {
            bank.others.remove(&who);
        }
        self.keep_bank(bank)
    }

    /// What was paid of an invoice from the bank account, the oldest first.
    #[must_use]
    pub fn paid_by(&self, invoice: InvoiceId) -> Vec<PaidBy> {
        self.bank.paid_by(invoice)
    }

    /// What payments and discounts have settled of every invoice, and the
    /// day of the last payment.
    pub(crate) fn settled(&self, invoice: InvoiceId) -> Option<(Decimal, NaiveDate)> {
        let paid = self.paid_by(invoice);
        let last = paid.last()?.transaction.date;
        Some((paid.iter().map(|p| p.amount + p.discount).sum(), last))
    }

    pub(crate) fn keep_bank(&mut self, bank: Bank) -> Result<()> {
        self.state.save_bank(&bank)?;
        self.bank = bank;
        Ok(())
    }
}

fn position(bank: &Bank, payment: PaymentId) -> Result<usize> {
    let found = bank.payments.iter().position(|p| p.id == payment);
    found.ok_or_else(|| refused("Die Zahlung wurde nicht gefunden."))
}

/// What is still open, as it would show on the account.
fn rest_on_account(row: &InvoiceRow) -> Option<Decimal> {
    let credit = row.kind == InvoiceKind::CreditNote;
    let waits = match credit {
        false => row.open,
        // A cancellation goes with its invoice; nobody pays either.
        true => {
            row.paid.is_none()
                && row.cancels.is_none()
                && row.duplicate_of.is_none()
                && row.status != Status::SetAside
        }
    };
    let rest = row.rest.filter(|r| waits && *r > Decimal::ZERO)?;
    let euro = row.currency.as_deref().is_none_or(|c| c == "EUR");
    let comes = (row.direction == Direction::Outgoing) != credit;
    euro.then_some(if comes { rest } else { -rest })
}
