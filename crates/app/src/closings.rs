//! The daily closings of a till: what they say, how they are booked, and what
//! only the owner can answer.
//!
//! They come from the till extension. Accounting books what it is sure about;
//! a closing with a movement or a payment without an account, or one whose
//! takings and payments differ, waits. [`Workspace::confirm_closing`] books it
//! with the owner's answers and can remember them for later closings.

use std::collections::BTreeSet;
use std::collections::btree_map::Entry;

use accounting::cash::{self, dsfinvk_vat_rate};
use accounting::close::{ClosingRef, z_number_gaps};
use accounting::rules::Outcome;
use accounting::{CashClosing, PaymentType, Period, PostingId, PostingRules, ReviewReason};
use chrono::NaiveDate;
use intake::{Put, PutOutcome};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use vault::{Document, Guid, LinkKind, LinkTarget};

use crate::bookings::{AccountInfo, active, open_date};
use crate::error::{Error, FieldProblem, Result};
use crate::reasons;
use crate::view::InvoiceId;
use crate::workspace::Workspace;

const DOC_TYPE: &str = "z_bon";

/// Where a closing stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosingState {
    /// Booked; its month is open.
    Booked,
    /// Booked and handed over.
    Locked,
    /// The owner is asked something.
    Waiting,
    /// The owner does not want it booked here.
    SetAside,
    /// No takings and no payments: nothing to book.
    Empty,
}

/// Takings at one VAT rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Takings {
    /// In percent; `None` if the till gives no single rate.
    pub rate: Option<Decimal>,
    /// What the till calls it, in German.
    pub label: String,
    /// With VAT.
    pub gross: Decimal,
}

/// A payment type or another movement, with its total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Movement {
    /// In German.
    pub label: String,
    /// The till's own name for it (`Visa`), if it says more.
    pub name: Option<String>,
    /// Money out of the till is negative.
    pub amount: Decimal,
}

/// Something of a closing that needs an account from the owner.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Takings at a VAT key without an account.
    Sales(u16),
    /// Another movement (GV_TYP).
    Case(String),
    /// A way to pay.
    Payment(PaymentType),
    /// What takings and payments differ by. Never remembered.
    Difference,
}

/// An [`Ask`] with what there is to know about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// What is asked.
    pub ask: Ask,
    /// In German, as in the lists of the closing.
    pub label: String,
    /// How much it is about.
    pub amount: Decimal,
    /// The account the owner chose before, or the usual one.
    pub suggested: Option<u32>,
    /// What it usually is, in German, with its account: the owner knows
    /// what the money was for, not the number.
    pub usual: Vec<(String, u32)>,
}

/// A daily closing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingRow {
    /// Its document.
    pub id: InvoiceId,
    /// The business day.
    pub date: NaiveDate,
    /// The closing number (Z-Nummer).
    pub number: String,
    /// The till.
    pub register: String,
    /// All takings, with VAT.
    pub takings: Decimal,
    /// Takings by VAT rate.
    pub by_rate: Vec<Takings>,
    /// Payments by type.
    pub payments: Vec<Movement>,
    /// Movements that are no takings: private withdrawals, vouchers.
    pub others: Vec<Movement>,
    /// Takings and movements minus payments: zero if the till adds up.
    pub difference: Decimal,
    /// Where it stands.
    pub state: ClosingState,
    /// What the owner is asked; empty unless it waits.
    pub questions: Vec<Question>,
    /// The day it would be booked on, if its month is locked already.
    pub booked_on: Option<NaiveDate>,
}

/// Closing numbers between two closings of a till that are not here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingGap {
    /// The till.
    pub register: String,
    /// The last number before the gap.
    pub after: u64,
    /// The first number after it.
    pub next: u64,
}

fn refused<T>(text: &str) -> Result<T> {
    Err(Error::Refused(text.into()))
}

pub(crate) fn is_closing(d: &Document) -> bool {
    d.doc_type == DOC_TYPE
}

fn sales_label(key: u16, rate: Option<Decimal>) -> String {
    match (key, rate) {
        (_, Some(rate)) => format!("{} %", rate.normalize().to_string().replace('.', ",")),
        (3 | 4, None) => "Durchschnittssatz".into(),
        (5, None) => "Nicht steuerbar".into(),
        (6, None) => "Steuerfrei".into(),
        (7, None) => "Steuersatz nicht ermittelbar".into(),
        (key, None) => format!("Steuerschlüssel {key}"),
    }
}

fn payment_label(p: PaymentType) -> &'static str {
    match p {
        PaymentType::Bar => "Bar",
        PaymentType::Unbar => "Unbar",
        PaymentType::Keine => "Ohne Zahlung",
        PaymentType::EcKarte => "Girocard",
        PaymentType::Kreditkarte => "Kreditkarte",
        PaymentType::ElZahlungsdienstleister => "Online-Bezahldienst",
        PaymentType::Guthabenkarte => "Guthabenkarte",
    }
}

/// The GV_TYP values of the standard (Anhang C) in plain words, with the
/// SKR03 account that is usual for them, if there is one.
const CASES: &[(&str, &str, Option<u32>)] = &[
    ("Umsatz", "Umsatz", None),
    ("Rabatt", "Rabatt", None),
    ("Aufschlag", "Aufschlag", None),
    ("Pfand", "Pfand", None),
    ("PfandRueckzahlung", "Pfand zurückgezahlt", None),
    ("ZuschussEcht", "Zuschuss", None),
    ("ZuschussUnecht", "Zuschuss", None),
    ("TrinkgeldAG", "Trinkgeld für den Betrieb", None),
    ("TrinkgeldAN", "Trinkgeld für Mitarbeiter", Some(1590)),
    (
        "EinzweckgutscheinKauf",
        "Gutschein verkauft (ein Steuersatz)",
        None,
    ),
    (
        "EinzweckgutscheinEinloesung",
        "Gutschein eingelöst (ein Steuersatz)",
        None,
    ),
    ("MehrzweckgutscheinKauf", "Gutschein verkauft", Some(1796)),
    (
        "MehrzweckgutscheinEinloesung",
        "Gutschein eingelöst",
        Some(1796),
    ),
    ("Forderungsentstehung", "Auf Rechnung verkauft", None),
    (
        "Forderungsaufloesung",
        "Rechnung an der Kasse bezahlt",
        None,
    ),
    ("Anzahlungseinstellung", "Anzahlung erhalten", Some(1719)),
    ("Anzahlungsaufloesung", "Anzahlung verrechnet", Some(1719)),
    ("Privateinlage", "Privateinlage", None),
    ("Privatentnahme", "Privatentnahme", None),
    ("Geldtransit", "Geld zwischen Kasse und Bank", None),
    ("Lohnzahlung", "Lohn aus der Kasse", None),
    ("Einzahlung", "Einzahlung", None),
    ("Auszahlung", "Auszahlung", None),
    ("DifferenzSollIst", "Kassendifferenz", None),
];

fn case_label(kind: &str) -> String {
    let known = CASES.iter().find(|(k, _, _)| *k == kind);
    known.map_or(kind, |(_, label, _)| label).into()
}

fn difference(c: &CashClosing) -> Decimal {
    let sales: Decimal = c.sales_by_vat_rate.iter().map(|s| s.gross).sum();
    let others: Decimal = c.other_business_cases.iter().map(|o| o.gross).sum();
    let payments: Decimal = c.payments_by_type.iter().map(|p| p.amount).sum();
    sales + others - payments
}

fn takings(c: &CashClosing) -> Decimal {
    c.sales_by_vat_rate.iter().map(|s| s.gross).sum()
}

/// Nothing in it moved any money.
fn is_empty(c: &CashClosing) -> bool {
    c.sales_by_vat_rate.iter().all(|s| s.gross.is_zero())
        && c.other_business_cases.iter().all(|o| o.gross.is_zero())
        && c.payments_by_type.iter().all(|p| p.amount.is_zero())
}

/// The original as the till extension writes it.
#[derive(Deserialize)]
struct Original {
    closing: serde_json::Value,
}

fn payload(original: &[u8]) -> Option<serde_json::Value> {
    let original: Original = serde_json::from_slice(original).ok()?;
    Some(original.closing)
}

fn read(id: Guid, original: &[u8]) -> Option<CashClosing> {
    let mut closing = payload(original)?;
    closing
        .as_object_mut()?
        .insert("source_document".into(), id.to_string().into());
    serde_json::from_value(closing).ok()
}

/// A closing as text for the tax adviser: DATEV takes no JSON.
pub(crate) fn text(c: &CashClosing) -> String {
    let mut out = format!(
        "Tagesabschluss {}\r\nKasse {}\r\n{}\r\n",
        c.z_number,
        c.register_id,
        c.date.format("%d.%m.%Y")
    );
    let mut part = |title: &str, rows: Vec<(String, Decimal)>| {
        if !rows.is_empty() {
            out += &format!("\r\n{title}\r\n");
            for (label, amount) in rows {
                out += &format!("{label:<40}{:>14} EUR\r\n", reasons::amount(amount));
            }
        }
    };
    let sales = c.sales_by_vat_rate.iter().map(|s| {
        let rate = dsfinvk_vat_rate(s.vat_key, c.date);
        (sales_label(s.vat_key, rate), s.gross)
    });
    part("Umsätze brutto nach Steuersatz", sales.collect());
    let others = c.other_business_cases.iter();
    let others = others.map(|o| (case_label(&o.kind), o.gross));
    part("Weitere Bewegungen", others.collect());
    let payments = c.payments_by_type.iter().map(|p| {
        let label = payment_label(p.payment_type);
        let name = p.name.as_deref().filter(|n| *n != label);
        let label = name.map_or(label.into(), |n| format!("{label} ({n})"));
        (label, p.amount)
    });
    part("Zahlungen", payments.collect());
    out
}

impl Workspace {
    fn closing_document(&self, id: InvoiceId) -> Result<&Document> {
        let d = self.vault().document(id).filter(|d| is_closing(d));
        d.ok_or_else(|| Error::Refused("Diesen Tagesabschluss gibt es nicht.".into()))
    }

    /// What a closing says. An original never changes, so it is read once.
    pub(crate) fn closing_data(&self, d: &Document) -> Option<CashClosing> {
        let mut known = self
            .closings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Entry::Vacant(e) = known.entry(d.guid) {
            e.insert(read(d.guid, &self.vault().original(d.guid).ok()?)?);
        }
        known.get(&d.guid).cloned()
    }

    /// What intake says about a closing with the number of one that is here
    /// already; `None` for a new one.
    pub(crate) fn known_closing(&self, id: &str, put: &Put) -> intake::Result<Option<PutOutcome>> {
        if put.doc_type.as_deref() != Some(DOC_TYPE) {
            return Ok(None);
        }
        let Some(guid) = self.vault().find_by_source(id, &put.source_ref) else {
            return Ok(None);
        };
        // Another version of the export may add columns: the amounts count.
        let same = read(guid, &self.vault().original(guid)?) == read(guid, &put.original);
        Ok(Some(if same {
            PutOutcome::Existing { guid }
        } else {
            PutOutcome::Rejected {
                reason:
                    "Er ist schon mit anderen Zahlen vorhanden. Der vorhandene bleibt unverändert."
                        .into(),
            }
        }))
    }

    /// A day without takings asks nothing.
    pub(crate) fn file_empty_closing(&mut self, id: Guid) -> intake::Result<()> {
        let waiting = |d: &&Document| is_closing(d) && d.inbox.is_some();
        let Some(d) = self.vault().document(id).filter(waiting) else {
            return Ok(());
        };
        if self.closing_data(d).is_some_and(|c| is_empty(&c)) {
            self.accounting.books().reviews.remove(&id.uuid());
            self.intake.vault_mut().file(id)?;
        }
        Ok(())
    }

    /// Closings a crash left filed but not booked.
    pub(crate) fn book_lost_closings(&mut self) -> Result<bool> {
        let lost: Vec<Guid> = {
            let books = self.accounting.books();
            self.vault()
                .documents()
                .filter(|d| is_closing(d) && d.inbox.is_none())
                .filter(|d| books.postings_of(d.guid).is_empty())
                .filter(|d| self.closing_data(d).is_some_and(|c| !is_empty(&c)))
                .map(|d| d.guid)
                .collect()
        };
        for id in &lost {
            if let Some(payload) = payload(&self.vault().original(*id)?) {
                self.intake.set_payload(*id, payload);
                self.intake.propose(*id)?;
            }
        }
        Ok(!lost.is_empty())
    }

    /// What accounting cannot know about a closing by itself, with the
    /// accounts the owner gave before.
    fn questions(&self, c: &CashClosing) -> Vec<Question> {
        let books = self.accounting.books();
        let (chart, rules) = (books.chart, &books.rules);
        // An SKR03 account in the chart in use.
        let usual = |skr03: u32| {
            let account = chart.accounts.iter();
            let mut account = account.filter(|a| a.skr03.unwrap_or(a.number) == skr03);
            account.next().map(|a| a.number)
        };
        let outcome = cash::propose(chart, &PostingRules::default(), c);
        let mut asks: Vec<Question> = Vec::new();
        for reason in outcome.reasons() {
            let question = match reason {
                ReviewReason::CashVatKey { .. } | ReviewReason::VatRate { .. } => {
                    let open = c.sales_by_vat_rate.iter().filter(|s| {
                        let rate = dsfinvk_vat_rate(s.vat_key, c.date);
                        rate.and_then(|r| chart.revenue_account(r)).is_none()
                    });
                    for s in open {
                        let suggested = rules.sales.get(&s.vat_key).copied();
                        let tax_free = (s.vat_key == 6).then(|| usual(8100)).flatten();
                        let question = Question {
                            ask: Ask::Sales(s.vat_key),
                            label: sales_label(s.vat_key, dsfinvk_vat_rate(s.vat_key, c.date)),
                            amount: s.gross,
                            suggested: suggested.or(tax_free),
                            usual: Vec::new(),
                        };
                        if !s.gross.is_zero() && asks.iter().all(|a| a.ask != question.ask) {
                            asks.push(question);
                        }
                    }
                    continue;
                }
                ReviewReason::BusinessCase { kind } => {
                    let of = c.other_business_cases.iter().filter(|o| o.kind == *kind);
                    let of: Vec<_> = of.collect();
                    // A voucher for one VAT rate is taxed when it is sold.
                    let rates: BTreeSet<_> = of
                        .iter()
                        .map(|o| o.vat_key.and_then(|k| dsfinvk_vat_rate(k, c.date)))
                        .collect();
                    let revenue = rates.first().copied().flatten();
                    let revenue =
                        revenue.filter(|_| rates.len() == 1 && kind.starts_with("Einzweck"));
                    let known = CASES.iter().find(|(k, _, _)| k == kind);
                    let roles = &chart.roles;
                    let usual_for = |all: [(&str, u32); 2]| all.map(|(l, n)| (l.into(), n)).into();
                    Question {
                        usual: match kind.as_str() {
                            "Auszahlung" => usual_for([
                                ("Privat", roles.private_withdrawal),
                                ("Zur Bank", roles.transit),
                            ]),
                            "Einzahlung" => usual_for([
                                ("Privat", roles.private_deposit),
                                ("Von der Bank", roles.transit),
                            ]),
                            _ => Vec::new(),
                        },
                        ask: Ask::Case(kind.clone()),
                        label: case_label(kind),
                        amount: of.iter().map(|o| o.gross).sum(),
                        suggested: rules
                            .business_cases
                            .get(kind)
                            .copied()
                            .or_else(|| known.and_then(|(_, _, n)| usual((*n)?)))
                            .or_else(|| chart.revenue_account(revenue?)),
                    }
                }
                ReviewReason::PaymentType { payment_type } => {
                    let of = c.payments_by_type.iter();
                    let of = of.filter(|p| p.payment_type == *payment_type);
                    let suggested = rules.payments.get(payment_type).copied();
                    Question {
                        ask: Ask::Payment(*payment_type),
                        label: payment_label(*payment_type).into(),
                        amount: of.map(|p| p.amount).sum(),
                        usual: Vec::new(),
                        suggested: suggested.or(match payment_type {
                            PaymentType::Guthabenkarte => usual(1796),
                            PaymentType::ElZahlungsdienstleister => Some(chart.roles.transit),
                            _ => None,
                        }),
                    }
                }
                ReviewReason::CashDifference { difference, .. } => Question {
                    ask: Ask::Difference,
                    label: "Differenz".into(),
                    amount: *difference,
                    suggested: None,
                    usual: Vec::new(),
                },
                _ => continue,
            };
            if asks.iter().all(|a| a.ask != question.ask) {
                asks.push(question);
            }
        }
        asks
    }

    fn closing_row(&self, d: &Document) -> Option<ClosingRow> {
        let c = self.closing_data(d)?;
        let state = if self.desk.set_aside.contains(&d.guid) {
            ClosingState::SetAside
        } else if d.inbox.is_some() {
            ClosingState::Waiting
        } else {
            let books = self.accounting.books();
            let postings = books.postings_of(d.guid);
            let locked = |date| books.ledger.is_locked(Period::of(date));
            if postings.is_empty() {
                ClosingState::Empty
            } else if postings.iter().all(|p| locked(p.date)) {
                ClosingState::Locked
            } else {
                ClosingState::Booked
            }
        };
        let questions = if state == ClosingState::Waiting {
            self.questions(&c)
        } else {
            Vec::new()
        };
        let day = open_date(&self.accounting.books().ledger, c.date);
        Some(ClosingRow {
            booked_on: Some(day).filter(|d| state == ClosingState::Waiting && *d != c.date),
            id: d.guid,
            date: c.date,
            takings: takings(&c),
            by_rate: c
                .sales_by_vat_rate
                .iter()
                .map(|s| {
                    let rate = dsfinvk_vat_rate(s.vat_key, c.date);
                    Takings {
                        rate,
                        label: sales_label(s.vat_key, rate),
                        gross: s.gross,
                    }
                })
                .collect(),
            payments: c
                .payments_by_type
                .iter()
                .map(|p| Movement {
                    label: payment_label(p.payment_type).into(),
                    name: p.name.clone(),
                    amount: p.amount,
                })
                .collect(),
            others: c
                .other_business_cases
                .iter()
                .map(|o| Movement {
                    label: case_label(&o.kind),
                    name: None,
                    amount: o.gross,
                })
                .collect(),
            difference: difference(&c),
            number: c.z_number,
            register: c.register_id,
            state,
            questions,
        })
    }

    /// The daily closings, newest first; of one month, or all.
    #[must_use]
    pub fn closings(&self, month: Option<Period>) -> Vec<ClosingRow> {
        let mut rows: Vec<ClosingRow> = self
            .vault()
            .documents()
            .filter(|d| is_closing(d))
            .filter_map(|d| self.closing_row(d))
            .filter(|r| month.is_none_or(|m| m.contains(r.date)))
            .collect();
        let number = |r: &ClosingRow| r.number.parse::<u64>().unwrap_or_default();
        rows.sort_by(|a, b| {
            let key = |r: &ClosingRow| (r.date, number(r));
            key(b)
                .cmp(&key(a))
                .then_with(|| a.register.cmp(&b.register))
        });
        rows
    }

    /// One closing.
    pub fn closing(&self, id: InvoiceId) -> Result<ClosingRow> {
        let d = self.closing_document(id)?;
        self.closing_row(d)
            .ok_or_else(|| Error::Damaged(format!("closing {id}")))
    }

    /// Closing numbers that are missing between two others of the same till.
    #[must_use]
    pub fn closing_gaps(&self) -> Vec<ClosingGap> {
        let all = self.vault().documents().filter(|d| is_closing(d));
        let all: Vec<ClosingRef> = all
            .filter_map(|d| self.closing_data(d))
            .map(|c| ClosingRef::from(&c))
            .collect();
        z_number_gaps(&all)
            .into_iter()
            .map(|g| ClosingGap {
                register: g.register_id,
                after: g.after,
                next: g.next,
            })
            .collect()
    }

    /// The accounts the owner can choose from for an [`Ask`].
    #[must_use]
    pub fn closing_accounts(&self) -> Vec<AccountInfo> {
        let books = self.accounting.books();
        let cash = books.chart.roles.cash;
        books
            .chart
            .accounts
            .iter()
            .filter(|a| a.number != cash)
            .map(|a| AccountInfo {
                number: a.number,
                name: a.name.clone(),
                vat_rate: a.automatic.as_ref().map(|a| a.rate),
            })
            .collect()
    }

    /// Books a waiting closing with the owner's answers, on its day or, if
    /// that month is locked, on the first open one. With `remember`, later
    /// closings are booked the same way without asking, and the waiting ones
    /// that ask nothing else are booked now. Returns how many were booked.
    pub fn confirm_closing(
        &mut self,
        id: InvoiceId,
        answers: &[(Ask, u32)],
        remember: bool,
    ) -> Result<usize> {
        let d = self.closing_document(id)?;
        if d.inbox.is_none() {
            return refused("Der Tagesabschluss ist schon gebucht.");
        }
        let closing = self
            .closing_data(d)
            .ok_or_else(|| Error::Damaged(format!("closing {id}")))?;
        let questions = self.questions(&closing);
        let mut rules = self.accounting.books().rules.clone();
        let mut difference = None;
        let mut problems = Vec::new();
        for (i, q) in questions.iter().enumerate() {
            let answer = answers.iter().find(|(ask, _)| *ask == q.ask);
            let Some((_, account)) = answer else {
                problems.push(FieldProblem::new(
                    format!("accounts.{i}"),
                    "Bitte angeben, wohin der Betrag gehört.",
                ));
                continue;
            };
            let mut one = PostingRules::default();
            let mut one_difference = None;
            match &q.ask {
                Ask::Sales(key) => {
                    one.sales.insert(*key, *account);
                    rules.sales.insert(*key, *account);
                }
                Ask::Case(kind) => {
                    one.business_cases.insert(kind.clone(), *account);
                    rules.business_cases.insert(kind.clone(), *account);
                }
                Ask::Payment(kind) => {
                    one.payments.insert(*kind, *account);
                    rules.payments.insert(*kind, *account);
                }
                Ask::Difference => {
                    one_difference = Some(*account);
                    difference = one_difference;
                }
            }
            // Whether this answer alone fits, so its own field says so.
            let books = self.accounting.books();
            let known =
                *account != books.chart.roles.cash && books.chart.account(*account).is_some();
            let tried = cash::propose_with(books.chart, &one, &closing, one_difference);
            let misfit = |r: &ReviewReason| matches!(r, ReviewReason::Tax(_));
            if !known || tried.reasons().iter().any(misfit) {
                problems.push(FieldProblem::new(
                    format!("accounts.{i}"),
                    format!("Das Konto {account} passt hier nicht."),
                ));
            }
        }
        if !problems.is_empty() {
            return Err(Error::Invalid(problems));
        }
        self.book_closing(id, &closing, &rules, difference)?;
        let mut booked = 1;
        if remember {
            self.accounting.books().rules = rules.clone();
            let waiting: Vec<(Guid, CashClosing)> = self
                .vault()
                .documents()
                .filter(|d| is_closing(d) && d.inbox.is_some())
                .filter(|d| !self.desk.set_aside.contains(&d.guid))
                .filter_map(|d| Some((d.guid, self.closing_data(d)?)))
                .collect();
            for (other, closing) in waiting {
                let sure = {
                    let books = self.accounting.books();
                    cash::propose(books.chart, &rules, &closing).is_proposal()
                };
                if sure {
                    self.book_closing(other, &closing, &rules, None)?;
                    booked += 1;
                }
            }
        }
        self.save()?;
        Ok(booked)
    }

    /// Books one closing as a whole or not at all.
    fn book_closing(
        &mut self,
        id: Guid,
        closing: &CashClosing,
        rules: &PostingRules,
        difference: Option<u32>,
    ) -> Result<()> {
        let new =
            {
                let mut books = self.accounting.books();
                let postings = match cash::propose_with(books.chart, rules, closing, difference) {
                    Outcome::Proposal(p) => p.postings,
                    Outcome::NeedsReview(r) => {
                        let text = r.reasons.first().map(|r| reasons::german(r).text);
                        return Err(Error::Refused(text.unwrap_or_default()));
                    }
                };
                let before = books.ledger.postings();
                let before = before.filter(|p| p.source_document == id.uuid()).count();
                let date = open_date(&books.ledger, closing.date);
                let mut ledger = books.ledger.clone();
                let mut new = Vec::new();
                for (i, mut p) in postings.into_iter().enumerate() {
                    p.date = date;
                    if before > 0 {
                        // Booked before and taken back.
                        p.id = PostingId::derive(id.uuid(), &format!("owner-{before}"), i);
                    }
                    let posted = ledger.post(p);
                    new.push(posted.map_err(|e| {
                        Error::Refused(format!("Die Buchung ist nicht möglich: {e}"))
                    })?);
                }
                books.ledger = ledger;
                books.reviews.remove(&id.uuid());
                new
            };
        let vault = self.intake.vault_mut();
        vault.file(id)?;
        for p in &new {
            vault.link(id, LinkTarget::Booking(p.to_string()), LinkKind::BookedAs)?;
        }
        self.desk.set_aside.remove(&id);
        Ok(())
    }

    /// Leaves a waiting closing out of the books, such as one the tax adviser
    /// has booked already. It stays archived; [`Workspace::take_back`] lets
    /// it wait again.
    pub fn set_closing_aside(&mut self, id: InvoiceId) -> Result<()> {
        if self.closing_document(id)?.inbox.is_none() {
            return refused("Der Tagesabschluss ist schon gebucht.");
        }
        self.desk.set_aside.insert(id);
        self.save()
    }

    /// Takes the booking of a closing back; it waits again. What went to the
    /// tax adviser already is reversed in the first open month.
    pub fn reopen_closing(&mut self, id: InvoiceId) -> Result<()> {
        if self.closing_document(id)?.inbox.is_some() {
            return refused("Der Tagesabschluss ist nicht gebucht.");
        }
        {
            let mut books = self.accounting.books();
            let booked = active(&books.ledger, id);
            if booked.is_empty() {
                return refused("Der Tagesabschluss ist nicht gebucht.");
            }
            let mut ledger = books.ledger.clone();
            for p in booked {
                let day = open_date(&ledger, p.date);
                ledger.reverse(p.id, day).map_err(|e| {
                    Error::Refused(format!("Die Buchung wurde nicht storniert: {e}"))
                })?;
            }
            books.ledger = ledger;
        }
        self.intake
            .vault_mut()
            .to_inbox(id, "Die Buchung wurde zurückgenommen.")?;
        self.save()
    }
}
