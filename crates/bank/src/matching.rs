//! Which open invoices a payment seems to pay. A suggestion: a person
//! confirms it.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::Transaction;

/// The largest cash discount that is taken for one: 5 %.
const MAX_DISCOUNT: Decimal = Decimal::from_parts(5, 0, 0, false, 2);
/// Usual cash discounts, in tenths of a percent.
const DISCOUNTS: [i64; 6] = [10, 20, 25, 30, 40, 50];
/// More open invoices of one partner are not tried in every combination.
const MAX_COMBINED: usize = 12;

/// An invoice or credit note that waits for money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInvoice<Id> {
    /// What the caller knows it by.
    pub id: Id,
    /// What is still open, as it would show on the account: positive for a
    /// customer's invoice, negative for a supplier's, and the other way
    /// round for a credit note.
    pub amount: Decimal,
    /// The invoice number.
    pub number: String,
    /// The day of the invoice.
    pub date: NaiveDate,
    /// The other side.
    pub name: String,
    /// The other side's account, without spaces.
    pub iban: Option<String>,
}

/// What a payment pays of one invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part<Id> {
    /// The invoice.
    pub id: Id,
    /// The money, with the sign it has on the account.
    #[serde(with = "rust_decimal::serde::str")]
    pub amount: Decimal,
    /// What was taken off as a cash discount, with the same sign.
    #[serde(with = "rust_decimal::serde::str")]
    pub discount: Decimal,
}

/// Why an invoice fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Its number is in the reference.
    Number,
    /// The amount is the same.
    Amount,
    /// It comes from, or goes to, the partner's account.
    Iban,
    /// The partner has the same name.
    Name,
    /// Several invoices together have the amount.
    Together,
    /// A credit note is deducted.
    CreditNote,
    /// The amount is right after a usual cash discount.
    Discount,
    /// Less than what is open.
    Less,
    /// More than what is open.
    More,
}

/// How much a person must look at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    /// It should be compared.
    Check,
    /// One invoice: its number, its partner, and the amount to the cent.
    Certain,
}

/// A suggestion for one payment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Match<Id> {
    /// What it pays.
    pub parts: Vec<Part<Id>>,
    /// Why.
    pub why: Vec<Why>,
    /// How certain that is.
    pub certainty: Certainty,
}

/// What `payment` seems to pay. `None` if nothing fits, or several fit
/// equally well.
#[must_use]
pub fn suggest<Id: Clone>(payment: &Transaction, open: &[OpenInvoice<Id>]) -> Option<Match<Id>> {
    if payment.amount.is_zero() || payment.currency != "EUR" {
        return None;
    }
    let all: Vec<Candidate<'_, Id>> = open
        .iter()
        .filter(|i| !i.amount.is_zero())
        .map(|i| Candidate::new(payment, i))
        .collect();
    by_number(payment, &all).or_else(|| by_partner(payment, &all))
}

struct Candidate<'a, Id> {
    invoice: &'a OpenInvoice<Id>,
    /// Its number is in the reference.
    named: bool,
    iban: bool,
    name: bool,
}

impl<'a, Id> Candidate<'a, Id> {
    fn new(payment: &Transaction, invoice: &'a OpenInvoice<Id>) -> Self {
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        let iban = same(&payment.iban, &invoice.iban);
        let name = payment
            .name
            .as_deref()
            .is_some_and(|n| same_name(n, &invoice.name));
        let named = mentions(&payment.reference, &invoice.number)
            // `17` stands in many references.
            && (is_telling(&invoice.number) || iban || name);
        Candidate {
            invoice,
            named,
            iban,
            name,
        }
    }

    fn partner(&self) -> bool {
        self.iban || self.name
    }

    /// The same way as the payment.
    fn pays(&self, payment: &Transaction) -> bool {
        self.invoice.amount.is_sign_negative() == payment.amount.is_sign_negative()
    }
}

fn total<Id>(of: &[&Candidate<'_, Id>]) -> Decimal {
    of.iter().map(|c| c.invoice.amount).sum()
}

/// Every one paid in full.
fn full<Id: Clone>(of: &[&Candidate<'_, Id>]) -> Vec<Part<Id>> {
    let part = |c: &&Candidate<'_, Id>| Part {
        id: c.invoice.id.clone(),
        amount: c.invoice.amount,
        discount: Decimal::ZERO,
    };
    of.iter().map(part).collect()
}

fn found<Id>(
    parts: Vec<Part<Id>>,
    of: &[&Candidate<'_, Id>],
    why: impl IntoIterator<Item = Why>,
    certainty: Certainty,
) -> Option<Match<Id>> {
    let mut why: BTreeSet<Why> = why.into_iter().collect();
    if of.iter().all(|c| c.named) {
        why.insert(Why::Number);
    }
    if of.iter().all(|c| c.iban) {
        why.insert(Why::Iban);
    } else if of.iter().all(|c| c.partner()) {
        why.insert(Why::Name);
    }
    if of.len() > 1 {
        why.insert(Why::Together);
    }
    Some(Match {
        parts,
        why: why.into_iter().collect(),
        certainty,
    })
}

/// Named, and the amount is right: does the partner fit as well?
fn certainty<Id>(of: &[&Candidate<'_, Id>]) -> Certainty {
    match of {
        [one] if one.partner() => Certainty::Certain,
        _ => Certainty::Check,
    }
}

/// The payer says which invoices it is for.
fn by_number<Id: Clone>(payment: &Transaction, all: &[Candidate<'_, Id>]) -> Option<Match<Id>> {
    let named: Vec<_> = all.iter().filter(|c| c.named).collect();
    if named.is_empty() {
        return None;
    }
    let sum = total(&named);
    if sum == payment.amount {
        return found(full(&named), &named, [Why::Amount], certainty(&named));
    }
    // Two partners may use the same number: then the partner decides.
    let ours: Vec<_> = named.iter().copied().filter(|c| c.partner()).collect();
    if !ours.is_empty() && ours.len() < named.len() && total(&ours) == payment.amount {
        return found(full(&ours), &ours, [Why::Amount], certainty(&ours));
    }
    // A credit note that was deducted without a word.
    let credit = |c: &&Candidate<'_, Id>| {
        !c.named && c.partner() && !c.pays(payment) && sum + c.invoice.amount == payment.amount
    };
    if let Some(note) = only(all.iter().filter(credit)) {
        let with: Vec<_> = named.iter().copied().chain([note]).collect();
        let why = [Why::Number, Why::Amount, Why::CreditNote];
        return found(full(&with), &with, why, Certainty::Check);
    }
    let payable: Vec<_> = named.iter().copied().filter(|c| c.pays(payment)).collect();
    let sum = total(&payable);
    if payable.is_empty() {
        return None;
    }
    if payment.amount.abs() > sum.abs() {
        return found(full(&payable), &payable, [Why::More], Certainty::Check);
    }
    if let Some(parts) = discounted(payment.amount, &payable) {
        return found(parts, &payable, [Why::Discount], Certainty::Check);
    }
    let [one] = payable[..] else { return None };
    let part = Part {
        id: one.invoice.id.clone(),
        amount: payment.amount,
        discount: Decimal::ZERO,
    };
    found(vec![part], &payable, [Why::Less], Certainty::Check)
}

/// The reference is of no help: the partner and the amount are.
fn by_partner<Id: Clone>(payment: &Transaction, all: &[Candidate<'_, Id>]) -> Option<Match<Id>> {
    // Nobody pays before there is an invoice, or not without its number.
    let known = |c: &&Candidate<'_, Id>| c.invoice.date <= payment.date;
    let partner: Vec<_> = all.iter().filter(known).filter(|c| c.partner()).collect();
    let same = |c: &&&Candidate<'_, Id>| c.invoice.amount == payment.amount;
    let exact: Vec<_> = partner.iter().copied().filter(|c| same(&c)).collect();
    match exact[..] {
        [one] => return found(full(&[one]), &[one], [Why::Amount], Certainty::Check),
        // The same amount every month: which month, only a person knows.
        [_, _, ..] => return None,
        [] => {}
    }
    if partner.len() <= MAX_COMBINED
        && let Some(together) = combination(payment.amount, &partner)
    {
        let credit = together.iter().any(|c| !c.pays(payment));
        let why = [Why::Amount, Why::CreditNote];
        let why = why.into_iter().take(1 + usize::from(credit));
        return found(full(&together), &together, why, Certainty::Check);
    }
    let cheaper = partner
        .iter()
        .copied()
        .filter(|c| c.pays(payment))
        .filter_map(|c| Some((c, with_discount(payment.amount, &[c])?)));
    if let Some((one, parts)) = only(cheaper) {
        return found(parts, &[one], [Why::Discount], Certainty::Check);
    }
    if !partner.is_empty() {
        return None;
    }
    // A stranger: somebody pays for somebody else, or trades under another
    // name.
    let one = only(all.iter().filter(known).filter(|c| same(&c)))?;
    found(full(&[one]), &[one], [Why::Amount], Certainty::Check)
}

/// The item, if it is the only one.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

/// The one combination of several that has the amount.
fn combination<'a, 'b, Id>(
    amount: Decimal,
    of: &[&'a Candidate<'b, Id>],
) -> Option<Vec<&'a Candidate<'b, Id>>> {
    let chosen = |set: u32| {
        let there = move |(i, _): &(usize, &&'a Candidate<'b, Id>)| set & (1 << i) != 0;
        of.iter().enumerate().filter(there).map(|(_, c)| *c)
    };
    let fits = |set: &u32| {
        set.count_ones() > 1 && chosen(*set).map(|c| c.invoice.amount).sum::<Decimal>() == amount
    };
    let set = only((1..1_u32 << of.len()).filter(fits))?;
    Some(chosen(set).collect())
}

fn cents(amount: Decimal) -> Decimal {
    amount.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// The usual cash discount that, taken off every one of these amounts, leaves
/// `amount` to the cent: its rate, and what is taken off each.
#[must_use]
pub fn usual_discount(amount: Decimal, of: &[Decimal]) -> Option<(Decimal, Vec<Decimal>)> {
    DISCOUNTS.iter().find_map(|rate| {
        let rate = Decimal::new(*rate, 3);
        let off: Vec<Decimal> = of.iter().map(|a| cents(*a * rate)).collect();
        let left = of.iter().sum::<Decimal>() - off.iter().sum::<Decimal>();
        (left == amount).then_some((rate, off))
    })
}

fn with_discount<Id: Clone>(amount: Decimal, of: &[&Candidate<'_, Id>]) -> Option<Vec<Part<Id>>> {
    let amounts: Vec<Decimal> = of.iter().map(|c| c.invoice.amount).collect();
    let (_, off) = usual_discount(amount, &amounts)?;
    let part = |(c, discount): (&&Candidate<'_, Id>, Decimal)| Part {
        id: c.invoice.id.clone(),
        amount: c.invoice.amount - discount,
        discount,
    };
    Some(of.iter().zip(off).map(part).collect())
}

/// Also an unusual one, if it is small and only one invoice is paid.
fn discounted<Id: Clone>(amount: Decimal, of: &[&Candidate<'_, Id>]) -> Option<Vec<Part<Id>>> {
    if let Some(parts) = with_discount(amount, of) {
        return Some(parts);
    }
    let [one] = of else { return None };
    let missing = one.invoice.amount - amount;
    let small = missing.abs() <= one.invoice.amount.abs() * MAX_DISCOUNT;
    small.then(|| {
        vec![Part {
            id: one.invoice.id.clone(),
            amount,
            discount: missing,
        }]
    })
}

/// Long enough not to be in a reference by chance.
fn is_telling(number: &str) -> bool {
    let letters = number.chars().filter(|c| c.is_alphanumeric()).count();
    let digits = number.chars().filter(char::is_ascii_digit).count();
    digits >= 3 && letters >= 5
}

/// Whether the invoice number stands in the text. Spaces and signs may be
/// others: `RE 2026/0004` is `RE-2026-0004`, but `R-28412` is not `R-2841`.
fn mentions(text: &str, number: &str) -> bool {
    /// Letters and digits in upper case, each with whether something stood
    /// before it that is neither.
    fn plain(text: &str) -> Vec<(char, bool)> {
        let mut gap = true;
        let mut out = Vec::new();
        for c in text.chars().flat_map(char::to_uppercase) {
            if c.is_alphanumeric() {
                out.push((c, std::mem::take(&mut gap)));
            } else {
                gap = true;
            }
        }
        out
    }
    let (text, number) = (plain(text), plain(number));
    if !number.iter().any(|(c, _)| c.is_ascii_digit()) {
        return false;
    }
    let ends = |a: char, b: (char, bool)| b.1 || a.is_ascii_digit() != b.0.is_ascii_digit();
    (0..=text.len().saturating_sub(number.len())).any(|from| {
        let to = from + number.len();
        to <= text.len()
            && text[from..to]
                .iter()
                .map(|(c, _)| c)
                .eq(number.iter().map(|(c, _)| c))
            && (from == 0 || ends(text[from - 1].0, text[from]))
            && (to == text.len() || ends(text[to - 1].0, text[to]))
    })
}

/// The words of a name that tell something.
fn words(name: &str) -> Vec<String> {
    const FORMS: [&str; 22] = [
        "gmbh",
        "mbh",
        "co",
        "kg",
        "ag",
        "ohg",
        "gbr",
        "ek",
        "e",
        "k",
        "ug",
        "haftungsbeschrankt",
        "se",
        "kgaa",
        "ltd",
        "inc",
        "sarl",
        "bv",
        "und",
        "u",
        "the",
        "inh",
    ];
    let plain = name
        .to_lowercase()
        .replace(['ä', 'á', 'à'], "a")
        .replace("ae", "a")
        .replace(['ö', 'ó'], "o")
        .replace("oe", "o")
        .replace(['ü', 'ú'], "u")
        .replace("ue", "u")
        .replace('ß', "ss")
        .replace(['é', 'è'], "e");
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !FORMS.contains(w))
        .map(String::from)
        .collect()
}

/// Whether both names seem to mean the same: all words of the shorter one are
/// in the other. Banks cut long names
/// off, so the last one may be only the beginning.
#[must_use]
pub fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let telling = short.iter().map(|w| w.chars().count()).sum::<usize>() >= 4;
    let last = short.len().saturating_sub(1);
    telling
        && short.iter().enumerate().all(|(i, w)| {
            let cut = i == last && w.chars().count() >= 4;
            long.iter().any(|l| {
                l == w
                    || (cut
                        && (l.starts_with(w.as_str()) || w.starts_with(l.as_str()) && l.len() >= 4))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_found_whatever_the_payer_makes_of_it() {
        assert!(mentions("Rechnung RE 2026/0004 vom 1.12.", "RE-2026-0004"));
        assert!(mentions("RE20260004", "RE-2026-0004"));
        assert!(mentions("RNr.R-2841/KdNr 10842", "R-2841"));
        assert!(mentions("R2841 10842", "R-2841"));
        assert!(!mentions("R-28412", "R-2841"));
        assert!(!mentions("Kundennummer 12841", "2841"));
        assert!(!mentions("", "2841"));
        assert!(!mentions("Danke", "Danke"));
    }

    #[test]
    fn names_are_compared_without_their_legal_form() {
        assert!(same_name("Nordpapier GmbH", "NORDPAPIER"));
        assert!(same_name(
            "Gaertnerei Gruen",
            "Gärtnerei Grün GmbH & Co. KG"
        ));
        assert!(same_name(
            "Obst und Gemuese Beispiel Handelsges",
            "Obst und Gemüse Beispiel Handelsgesellschaft"
        ));
        assert!(!same_name("Kaffee Nord GmbH", "Kaffee Süd GmbH"));
        assert!(!same_name("GmbH", "Nordpapier GmbH"));
        assert!(!same_name("", ""));
    }
}
