//! What a document seems to say, as suggestions for a person to confirm.
//!
//! Every value names the place it was read from and whether it is certain:
//! labelled plainly, or proven by a check digit or by the sums. What is not
//! found stays empty; nothing is filled in from likelihood alone.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Days, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::page::{Area, Document, Word};
use crate::values::{self, key};

/// Below this a recognised line is not certain.
const SURE: f32 = 0.93;

/// A value and where it stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Value<T> {
    /// The value.
    pub value: T,
    /// Whether it is certain. Otherwise a person has to look.
    pub sure: bool,
    /// The page it stands on, from 0; `None` if it was worked out.
    pub at: Option<(usize, Area)>,
}

/// What kind of document it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// An invoice.
    Invoice,
    /// A credit note: the money goes the other way.
    CreditNote,
    /// Probably no invoice.
    Other(Other),
}

/// What it seems to be instead of an invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Other {
    /// Terms and conditions.
    Terms,
    /// It says "Lieferschein".
    DeliveryNote,
    /// Advertising.
    Advert,
    /// A shipping confirmation.
    Shipping,
    /// A price list.
    PriceList,
    /// It says "Angebot".
    Offer,
    /// A privacy notice.
    Privacy,
    /// An order confirmation.
    OrderConfirmation,
    /// A reminder of an unpaid invoice.
    Reminder,
    /// Nothing an invoice has was found.
    Unknown,
}

impl Other {
    /// Whether it is safe to propose putting it aside. A reminder or an
    /// unknown letter may matter.
    #[must_use]
    pub fn harmless(self) -> bool {
        !matches!(self, Other::Reminder | Other::Unknown)
    }
}

/// The share of one VAT rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    /// In percent.
    pub rate: Decimal,
    /// Without VAT.
    pub net: Decimal,
    /// The VAT.
    pub vat: Decimal,
}

/// What a document seems to say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    /// What it is.
    pub kind: Kind,
    /// Whether that is certain.
    pub kind_sure: bool,
    /// The sender, or the first words.
    pub opening: String,
    /// Too little could be read: a poor scan.
    pub hard_to_read: bool,
    /// ISO 4217. Of an invoice in another currency the amounts are left out.
    pub currency: String,
    /// The supplier's name.
    pub supplier: Option<Value<String>>,
    /// The supplier's VAT ID.
    pub vat_id: Option<Value<String>>,
    /// The invoice number.
    pub number: Option<Value<String>>,
    /// The invoice date.
    pub date: Option<Value<NaiveDate>>,
    /// Payable until.
    pub due_date: Option<Value<NaiveDate>>,
    /// Total without VAT. Positive, also on a credit note.
    pub net: Option<Value<Decimal>>,
    /// The VAT.
    pub vat: Option<Value<Decimal>>,
    /// Total with VAT.
    pub gross: Option<Value<Decimal>>,
    /// Still to pay.
    pub due: Option<Value<Decimal>>,
    /// The account to pay to, without spaces.
    pub iban: Option<Value<String>>,
    /// What to write on the transfer.
    pub reference: Option<Value<String>>,
    /// The amounts by VAT rate, if they add up to the totals.
    pub rates: Vec<Rate>,
    /// Quarter turns, clockwise, that put each page upright.
    pub turns: Vec<u8>,
}

/// A business as documents name it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Business {
    /// Its name.
    pub name: String,
    /// Its VAT ID, empty if unknown.
    pub vat_id: String,
    /// Its bank account, empty if unknown.
    pub iban: String,
}

/// Whom the reader knows already.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Who receives the documents. Never taken for the supplier.
    pub own: Business,
    /// Suppliers of earlier invoices.
    pub suppliers: Vec<Business>,
}

/// A line of the document with what it takes to find its neighbours.
struct Cell<'a> {
    page: usize,
    words: Vec<Word>,
    confidence: f32,
    area: Area,
    /// The middle of its height, as if the page lay straight.
    middle: f32,
    line: &'a crate::page::Line,
}

impl Cell<'_> {
    fn text(&self) -> String {
        self.line.text()
    }

    fn texts(&self) -> Vec<&str> {
        self.words.iter().map(|w| w.text.as_str()).collect()
    }

    fn key(&self) -> String {
        key(&self.text())
    }

    /// The place of the words `from..to`.
    fn place(&self, from: usize, to: usize) -> Option<(usize, Area)> {
        let areas = self.words.get(from..to)?.iter().map(|w| w.area);
        areas.reduce(Area::with).map(|a| (self.page, a))
    }
}

/// `Nr.:R-2841` is a label and a value.
fn split_labels(words: &[Word]) -> Vec<Word> {
    let mut out = Vec::new();
    for w in words {
        let cut = w.text.find(':').map(|i| i + 1);
        let label = |t: &str| t.chars().filter(|c| c.is_alphabetic()).count() >= 2;
        match cut {
            Some(i) if i < w.text.len() && label(&w.text[..i]) && !w.text[i..].starts_with('/') => {
                let share = w.text[..i].chars().count() as f32 / w.text.chars().count() as f32;
                let (a, b) = (w.area, w.area.w * share);
                out.push(Word {
                    text: w.text[..i].into(),
                    area: Area { w: b, ..a },
                });
                out.push(Word {
                    text: w.text[i..].into(),
                    area: Area {
                        x: a.x + b,
                        w: a.w - b,
                        ..a
                    },
                });
            }
            _ => out.push(w.clone()),
        }
    }
    out
}

struct Text<'a> {
    cells: Vec<Cell<'a>>,
}

impl<'a> Text<'a> {
    fn new(document: &'a Document) -> Self {
        let mut cells = Vec::new();
        for (page, p) in document.pages.iter().enumerate() {
            for line in &p.lines {
                let area = line.area();
                cells.push(Cell {
                    page,
                    words: split_labels(&line.words),
                    confidence: line.confidence,
                    area,
                    middle: area.middle() - p.slope * (area.x + area.w / 2.0 - 0.5),
                    line,
                });
            }
        }
        cells.sort_by(|a, b| {
            let up = a.page.cmp(&b.page).then(a.middle.total_cmp(&b.middle));
            up.then(a.area.x.total_cmp(&b.area.x))
        });
        Text { cells }
    }

    fn same_row(a: &Cell<'_>, b: &Cell<'_>) -> bool {
        a.page == b.page && (a.middle - b.middle).abs() < 0.55 * a.area.h.min(b.area.h).max(0.004)
    }

    /// The cell next to it on the right.
    fn right_of(&self, i: usize) -> Option<usize> {
        let c = &self.cells[i];
        let right = |o: &&Cell<'_>| Self::same_row(c, o) && o.area.x > c.area.x + 0.5 * c.area.w;
        let next = self.cells.iter().filter(right);
        let next = next.min_by(|a, b| a.area.x.total_cmp(&b.area.x))?;
        self.cells.iter().position(|o| std::ptr::eq(o, next))
    }

    /// The cell under it, not far away.
    fn below(&self, i: usize) -> Option<usize> {
        let c = &self.cells[i];
        let far = 3.2 * c.area.h.max(0.008);
        self.cells.iter().position(|o| {
            o.page == c.page
                && o.middle > c.middle + 0.6 * c.area.h
                && o.middle < c.middle + far
                && o.area.x < c.area.right()
                && o.area.right() > c.area.x
        })
    }

    /// Every place one of `labels` stands: cell, first word, word after it.
    fn labels(&self, labels: &[&str]) -> Vec<(usize, usize, usize)> {
        let mut found = Vec::new();
        for (c, cell) in self.cells.iter().enumerate() {
            let mut from = 0;
            while from < cell.words.len() {
                let mut joined = String::new();
                let mut longest = None;
                for (to, word) in cell.words.iter().enumerate().skip(from).take(5) {
                    joined.push_str(&key(&word.text));
                    if labels.contains(&joined.as_str()) {
                        longest = Some(to + 1);
                    }
                }
                match longest {
                    Some(to) => {
                        found.push((c, from, to));
                        from = to;
                    }
                    None => from += 1,
                }
            }
        }
        found
    }

    /// The first value `read` finds after a label: in the rest of its line,
    /// else to the right, else below.
    fn after<T>(
        &self,
        (cell, _, to): (usize, usize, usize),
        read: impl Fn(&[&str]) -> Option<(T, usize, bool)>,
    ) -> Option<Value<T>> {
        let value = |c: usize, from: usize| {
            let texts = self.cells[c].texts();
            let (value, n, sure) = read(texts.get(from..).filter(|w| !w.is_empty())?)?;
            Some(Value {
                value,
                sure: sure && self.cells[c].confidence >= SURE,
                at: self.cells[c].place(from, from + n),
            })
        };
        if to < self.cells[cell].words.len() {
            return value(cell, to);
        }
        let right = self.right_of(cell);
        right
            .and_then(|c| value(c, 0))
            .or_else(|| value(self.below(cell)?, 0))
    }
}

/// The best of several readings: certain only if they agree.
fn agreed<T: PartialEq>(mut found: Vec<Value<T>>) -> Option<Value<T>> {
    if found.is_empty() {
        return None;
    }
    let same = found.iter().all(|f| f.value == found[0].value);
    // The same value may be read well in one place and badly in another.
    let best = found.iter().position(|f| f.sure && same).unwrap_or(0);
    let mut first = found.swap_remove(best);
    first.sure &= same;
    Some(first)
}

// ---- number --------------------------------------------------------------

const NUMBER: &[&str] = &[
    "rechnungsnummer",
    "rechnungsnr",
    "rechnungnr",
    "rechnungnummer",
    "rechnungsno",
    "rechnungsnrnummer",
    "belegnummer",
    "belegnr",
    "rgnr",
    "renr",
    "rechnr",
    "gutschriftnummer",
    "gutschriftsnummer",
    "gutschriftnr",
    "gutschriftsnr",
    "gutschriftennr",
    "korrekturnummer",
    "rechnungskorrekturnr",
    "stornorechnungnr",
    "invoicenumber",
    "invoiceno",
    "invoicenr",
    "invoiceid",
    "creditnotenumber",
    "creditnoteno",
];
const NUMBER_TITLE: &[&str] = &[
    "rechnung",
    "invoice",
    "gutschrift",
    "rechnungskorrektur",
    "stornorechnung",
    "schlussrechnung",
    "abschlagsrechnung",
    "teilrechnung",
    "creditnote",
];

/// A document number at the start of `words`.
fn number(words: &[&str]) -> Option<(String, usize, bool)> {
    let clean = |w: &str| {
        let w = w.trim_matches(|c: char| ",;:()[]#".contains(c));
        w.trim_end_matches('.').to_string()
    };
    let digits = |w: &str| w.chars().filter(char::is_ascii_digit).count();
    let skip = words.iter().take_while(|w| clean(w).is_empty()).count();
    let words = &words[skip..];
    let first = clean(words.first()?);
    let looks = |w: &str| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-/._".contains(c))
    };
    if !looks(&first) || values::date(words).is_some() || values::amount(&first).is_some() {
        return None;
    }
    let mut number = first.clone();
    let mut taken = 1;
    if digits(&first) == 0 {
        // `RE 2026 0815`
        let prefix = first.len() <= 4 && first.chars().all(|c| c.is_ascii_uppercase());
        let next = clean(words.get(1).filter(|_| prefix)?);
        if digits(&next) == 0 || !looks(&next) {
            return None;
        }
        number = format!("{first} {next}");
        taken = 2;
    }
    // `9000 1234`: nothing but digits, to the end of the line.
    let rest: Vec<String> = words[taken..].iter().map(|w| clean(w)).collect();
    let plain = |w: &String| !w.is_empty() && digits(w) == w.len() && w.len() >= 2;
    if !rest.is_empty()
        && rest.len() <= 3
        && digits(&first) == first.len()
        && rest.iter().all(plain)
    {
        number = format!("{number} {}", rest.join(" "));
        taken += rest.len();
    }
    (number.len() <= 40 && digits(&number) >= 1).then_some((number, skip + taken, true))
}

fn find_number(text: &Text<'_>) -> (Option<Value<String>>, bool) {
    let read = |labels: &[&str]| -> Vec<Value<String>> {
        let places = text.labels(labels).into_iter();
        places
            .filter(|(c, from, _)| {
                // `zur Rechnung RE-7001`, `Ihre Gutschrift 12`: another one.
                let before = from
                    .checked_sub(1)
                    .map(|i| key(&text.cells[*c].words[i].text));
                !before.is_some_and(|b| {
                    [
                        "zur", "zu", "der", "ihrer", "unserer", "to", "for", "alte", "von",
                    ]
                    .contains(&b.as_str())
                })
            })
            .filter_map(|place| text.after(place, number))
            .collect()
    };
    let labelled = agreed(read(NUMBER));
    let strong = labelled.is_some();
    let titled = || {
        let in_line = text.labels(NUMBER_TITLE).into_iter();
        let in_line = in_line.filter(|(c, from, to)| {
            *to < text.cells[*c].words.len() && *from <= 1 && text.cells[*c].words.len() <= 8
        });
        agreed(
            in_line
                .filter_map(|place| text.after(place, number))
                .collect(),
        )
    };
    (labelled.or_else(titled), strong)
}

// ---- dates ---------------------------------------------------------------

const DATE: &[&str] = &[
    "rechnungsdatum",
    "belegdatum",
    "ausstellungsdatum",
    "gutschriftsdatum",
    "gutschriftdatum",
    "rechnungsdatumlieferdatum",
    "rechnungslieferdatum",
    "rechnungvom",
    "gutschriftvom",
    "invoicedate",
    "dateofissue",
    "issuedate",
    "dateofinvoice",
];
const DATE_WEAK: &[&str] = &["datum", "date"];
const DUE: &[&str] = &[
    "fälligam",
    "fällig",
    "fälligkeit",
    "fälligkeitsdatum",
    "zahlbarbis",
    "zahlbarbiszum",
    "zahlbaram",
    "zahlenbis",
    "zahlungbis",
    "zahlungbiszum",
    "zahlungsziel",
    "zahlungsfrist",
    "duedate",
    "dueon",
    "dueby",
    "paymentdue",
    "datedue",
];

fn find_date(text: &Text<'_>, number: Option<&Value<String>>) -> Option<Value<NaiveDate>> {
    let read = |labels: &[&str]| -> Vec<Value<NaiveDate>> {
        let places = text.labels(labels).into_iter();
        places.filter_map(|p| text.after(p, values::date)).collect()
    };
    if let Some(date) = agreed(read(DATE)) {
        return Some(date);
    }
    // `Rechnung R-2026-017 vom 23.11.2026`
    let place = number.and_then(|n| n.at);
    for cell in &text.cells {
        let texts = cell.texts();
        let Some(vom) = texts.iter().position(|w| key(w) == "vom") else {
            continue;
        };
        let here = place.is_some_and(|(page, a)| {
            page == cell.page && a.x >= cell.area.x - 0.01 && a.y == cell.area.y
        });
        if here && let Some((value, n, sure)) = values::date(&texts[vom + 1..]) {
            return Some(Value {
                value,
                sure: sure && cell.confidence >= SURE,
                at: cell.place(vom + 1, vom + 1 + n),
            });
        }
    }
    if let Some(date) = agreed(read(DATE_WEAK)) {
        return Some(date);
    }
    // `Kiel, den 28.12.2026`: the only date in the upper half.
    let upper = text.cells.iter().filter(|c| c.page == 0 && c.middle < 0.45);
    let found: Vec<Value<NaiveDate>> = upper
        .flat_map(|c| {
            let texts = c.texts();
            (0..texts.len())
                .filter_map(|i| {
                    let (value, n, _) = values::date(&texts[i..])?;
                    // `zur Rechnung vom 01.11.2026` is another day.
                    let alone = i == 0 && n == texts.len();
                    let den = i > 0 && (key(texts[i - 1]) == "den" || texts[i - 1].ends_with(','));
                    if !alone && !den {
                        return None;
                    }
                    Some(Value {
                        value,
                        sure: false,
                        at: c.place(i, i + n),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let one = found.iter().all(|f| f.value == found[0].value);
    found.into_iter().next().filter(|_| one)
}

/// The sentences of a line, as ranges of its words.
fn sentences(words: &[&str]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, w) in words.iter().enumerate() {
        let letters = w.trim_end_matches('.');
        let ends = (w.ends_with('.') && letters.chars().count() > 3) || w.ends_with([';', '!']);
        if ends || i + 1 == words.len() {
            out.push(from..i + 1);
            from = i + 1;
        }
    }
    out
}

fn find_due_date(text: &Text<'_>, date: Option<&Value<NaiveDate>>) -> Option<Value<NaiveDate>> {
    let labelled: Vec<Value<NaiveDate>> = text
        .labels(DUE)
        .into_iter()
        .filter(|(c, ..)| !text.cells[*c].key().contains("skonto"))
        .filter_map(|p| text.after(p, values::date))
        .collect();
    if let Some(due) = agreed(labelled) {
        return Some(due);
    }
    let mut days = None;
    for cell in &text.cells {
        let texts = cell.texts();
        for range in sentences(&texts) {
            let words = &texts[range.clone()];
            let k = key(&words.concat());
            let about = [
                "zahl",
                "überweis",
                "fällig",
                "begleich",
                "eingezogen",
                "abgebucht",
                "lastschrift",
                "due",
                "payable",
                "payment",
            ];
            if !about.iter().any(|a| k.contains(a)) || k.contains("skonto") || k.contains("angebot")
            {
                continue;
            }
            for (i, w) in words.iter().enumerate() {
                let before = i.checked_sub(1).map(|i| key(words[i])).unwrap_or_default();
                if ["bis", "zum", "am", "by", "on", "before"].contains(&before.as_str())
                    && let Some((value, n, sure)) = values::date(&words[i..])
                {
                    return Some(Value {
                        value,
                        sure: sure && cell.confidence >= SURE,
                        at: cell.place(range.start + i, range.start + i + n),
                    });
                }
                // `innerhalb von 14 Tagen`, `30 Tage netto`, `net 30`
                let count: Option<u64> = w.trim_matches(|c: char| "().".contains(c)).parse().ok();
                let next = words.get(i + 1).map(|w| key(w)).unwrap_or_default();
                let unit =
                    ["tage", "tagen", "days", "kalendertagen", "tag"].contains(&next.as_str());
                if let Some(n) = count.filter(|n| *n <= 120 && (unit || before == "net"))
                    && days.is_none()
                {
                    let to = range.start + i + if unit { 2 } else { 1 };
                    days = Some((n, cell.place(range.start + i, to)));
                }
            }
            let at_once = [
                "sofort",
                "umgehend",
                "uponreceipt",
                "nacherhalt",
                "beierhalt",
            ];
            if days.is_none() && at_once.iter().any(|a| k.contains(a)) {
                days = Some((0, cell.place(range.start, range.end)));
            }
        }
    }
    // Counted from the invoice date; the terms may mean another day.
    let (n, at) = days?;
    Some(Value {
        value: date?.value.checked_add_days(Days::new(n))?,
        sure: false,
        at,
    })
}

// ---- amounts -------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Total {
    Net,
    NetWeak,
    Vat,
    Gross,
    GrossWeak,
    Due,
}

/// What a label in front of an amount means.
fn total(label: &str) -> Option<Total> {
    let has = |words: &[&str]| words.iter().any(|w| label.contains(w));
    let starts = |words: &[&str]| words.iter().any(|w| label.starts_with(w));
    if has(&[
        "skonto",
        "anzahlung",
        "einzel",
        "übertrag",
        "rabatt",
        "bereitsgezahlt",
        "erhalten",
    ]) {
        return None;
    }
    if has(&[
        "zuzahlen",
        "zahlbetrag",
        "offenerbetrag",
        "restbetrag",
        "zahlungsbetrag",
        "überweisungsbetrag",
        "amountdue",
        "balancedue",
        "totaldue",
        "rechnungsrest",
    ]) {
        return Some(Total::Due);
    }
    // Not `Kunststück`: the letters alone are everywhere.
    let vat_words = [
        "mwst",
        "mehrwertsteuer",
        "umsatzsteuer",
        "19ust",
        "7ust",
        "vat",
        "salestax",
        "ustauf",
        "ustbetrag",
        "0ust",
    ];
    let vat = has(&vat_words) || starts(&["ust", "zzglust", "zuzüglichust", "steuerbetrag"]);
    if vat {
        if starts(&["inkl", "incl", "enthalt", "darin", "davon", "includes"]) {
            return Some(Total::Vat);
        }
        if has(&["inkl", "incl", "brutto", "mitmwst"]) {
            return Some(Total::Gross);
        }
        if has(&["exkl", "excl", "ohne", "vormwst", "netto", "before"]) {
            return Some(Total::Net);
        }
        return Some(Total::Vat);
    }
    if has(&["brutto", "grandtotal"]) {
        return Some(Total::Gross);
    }
    if has(&["netto", "netamount", "totalnet", "nettotal"]) || label == "net" {
        return Some(Total::Net);
    }
    if has(&["zwischensumme", "subtotal", "warenwert", "warensumme"]) {
        return Some(Total::NetWeak);
    }
    if has(&[
        "gesamtbetrag",
        "rechnungsbetrag",
        "endbetrag",
        "endsumme",
        "gesamtsumme",
        "rechnungssumme",
        "gutschriftsbetrag",
        "gutschriftbetrag",
        "rechnungstotal",
        "totalamount",
        "invoicetotal",
        "gesamtpreis",
        "gesamteur",
    ]) {
        return Some(Total::Gross);
    }
    ["summe", "gesamt", "total", "betrag", "summeeur", "totaleur"]
        .contains(&label)
        .then_some(Total::GrossWeak)
}

struct Amount {
    value: Decimal,
    at: (usize, Area),
    confident: bool,
}

/// Amounts in a row with what stands before them.
struct Entry {
    label: String,
    rate: Option<Decimal>,
    amounts: Vec<Amount>,
}

fn entries(text: &Text<'_>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut i = 0;
    while i < text.cells.len() {
        let mut row = vec![i];
        while row.last().unwrap() + 1 < text.cells.len()
            && Text::same_row(&text.cells[i], &text.cells[row.last().unwrap() + 1])
        {
            row.push(row.last().unwrap() + 1);
        }
        i = row.last().unwrap() + 1;
        row.sort_by(|a, b| text.cells[*a].area.x.total_cmp(&text.cells[*b].area.x));
        let new = || Entry {
            label: String::new(),
            rate: None,
            amounts: Vec::new(),
        };
        let mut entry = new();
        for c in row {
            let cell = &text.cells[c];
            let texts = cell.texts();
            let mut w = 0;
            while w < texts.len() {
                if let Some((rate, n)) = values::percent(&texts[w..]) {
                    if !entry.amounts.is_empty() {
                        out.push(std::mem::replace(&mut entry, new()));
                    }
                    entry.rate = Some(rate);
                    entry.label.push_str(&key(&rate.to_string()));
                    w += n;
                    continue;
                }
                if values::date(&texts[w..]).is_none()
                    && let Some(value) = values::amount(texts[w])
                {
                    // `Netto  MwSt.  Brutto` and the amounts below.
                    if entry.label.is_empty()
                        && let Some(above) = heading(text, c)
                    {
                        entry.label = above;
                    }
                    let minus = w > 0 && ["-", "−", "–"].contains(&texts[w - 1]);
                    entry.amounts.push(Amount {
                        value: if minus { -value } else { value },
                        at: cell.place(w, w + 1).expect("a word"),
                        confident: cell.confidence >= SURE,
                    });
                    let headed = texts.len() <= 2 && heading(text, c).is_some();
                    if headed && entry.rate.is_none() && total(&entry.label).is_some() {
                        out.push(std::mem::replace(&mut entry, new()));
                    }
                } else if texts[w].chars().any(char::is_alphanumeric)
                    && !["eur", "euro"].contains(&key(texts[w]).as_str())
                {
                    if !entry.amounts.is_empty() {
                        out.push(std::mem::replace(&mut entry, new()));
                    }
                    entry.label.push_str(&key(texts[w]));
                }
                w += 1;
            }
        }
        if !entry.amounts.is_empty() {
            out.push(entry);
        }
    }
    out
}

/// The label over a cell, if it stands in a row of them.
fn heading(text: &Text<'_>, cell: usize) -> Option<String> {
    let c = &text.cells[cell];
    let above = text.cells[..cell].iter().rev().filter(|o| {
        o.page == c.page
            && o.middle < c.middle - 0.6 * c.area.h
            && o.middle > c.middle - 5.0 * c.area.h.max(0.008)
            && o.area.x < c.area.right()
            && o.area.right() > c.area.x
    });
    let mut above = above.skip_while(|o| o.texts().iter().any(|w| values::amount(w).is_some()));
    let label = above.next()?.key();
    total(&label).map(|_| label)
}

#[derive(Default)]
struct Totals {
    net: Option<Value<Decimal>>,
    vat: Option<Value<Decimal>>,
    gross: Option<Value<Decimal>>,
    due: Option<Value<Decimal>>,
    rates: Vec<Rate>,
    negative: bool,
}

/// The VAT of `net` at `rate`, give or take the rounding of lines.
fn fits(net: Decimal, rate: Decimal, vat: Decimal) -> bool {
    (net * rate / Decimal::ONE_HUNDRED - vat).abs() <= Decimal::new(3, 2)
}

fn find_totals(text: &Text<'_>, tax_free: bool) -> Totals {
    let entries = entries(text);
    let value = |a: &Amount, sure: bool| Value {
        value: a.value,
        sure,
        at: Some(a.at),
    };
    // Totals stand at the end: the last one counts.
    let labelled = |wanted: Total| -> Vec<&Amount> {
        let found = entries.iter().rev();
        found
            .filter(|e| total(&e.label) == Some(wanted))
            .filter_map(|e| e.amounts.last())
            .collect()
    };
    // The VAT by rate, and the net amount where the row has it.
    let mut by_rate: BTreeMap<Decimal, (&Amount, Option<Decimal>)> = BTreeMap::new();
    let mut plain_vat: Vec<&Amount> = Vec::new();
    for e in &entries {
        let vat_label = total(&e.label) == Some(Total::Vat);
        let Some(rate) = e.rate else {
            if vat_label {
                plain_vat.extend(e.amounts.last());
            }
            continue;
        };
        let pairs = || {
            e.amounts
                .iter()
                .flat_map(|a| e.amounts.iter().map(move |b| (a, b)))
        };
        let pair = pairs().find(|(net, vat)| {
            !rate.is_zero() && !vat.value.is_zero() && fits(net.value, rate, vat.value)
        });
        if let Some((net, vat)) = pair {
            by_rate.insert(rate, (vat, Some(net.value)));
        } else if vat_label && let Some(vat) = e.amounts.last() {
            // The row with the net amount says more than one without.
            let known = by_rate.get(&rate).is_some_and(|(_, net)| net.is_some());
            if !known {
                by_rate.insert(rate, (vat, None));
            }
        }
    }
    // `MwSt. 7 % auf 200,00` is a row of its own in front of its amount.
    for pair in entries.windows(2) {
        if let ([a, b], Some(rate)) = (pair, pair[0].rate)
            && let (Some(net), Some(vat)) = (a.amounts.last(), b.amounts.first())
            && total(&a.label) == Some(Total::Vat)
            && b.rate.is_none()
            && !rate.is_zero()
            && fits(net.value, rate, vat.value)
        {
            by_rate.insert(rate, (vat, Some(net.value)));
        }
    }
    let nets: Vec<&Amount> = labelled(Total::Net)
        .into_iter()
        .chain(labelled(Total::NetWeak))
        .collect();
    let mut grosses = labelled(Total::Gross);
    let strong = grosses.len();
    grosses.extend(labelled(Total::GrossWeak));
    let dues = labelled(Total::Due);
    grosses.extend(labelled(Total::Due));

    let sum: Decimal = by_rate.values().map(|(vat, _)| vat.value).sum();
    let mut vats: Vec<(Decimal, Option<&Amount>)> = Vec::new();
    if !by_rate.is_empty() {
        let one = by_rate.values().next().filter(|_| by_rate.len() == 1);
        vats.push((sum, one.map(|(vat, _)| *vat)));
    }
    vats.extend(plain_vat.iter().rev().map(|a| (a.value, Some(*a))));
    vats.extend(by_rate.values().map(|(a, _)| (a.value, Some(*a))));

    let mut totals = Totals::default();
    // Three that add up prove each other.
    'proof: for gross in &grosses {
        for (vat, vat_at) in &vats {
            for net in &nets {
                if net.value + vat == gross.value && !gross.value.is_zero() {
                    totals.net = Some(value(net, true));
                    totals.gross = Some(value(gross, true));
                    totals.vat = Some(Value {
                        value: *vat,
                        sure: true,
                        at: vat_at.map(|a| a.at),
                    });
                    break 'proof;
                }
            }
        }
    }
    if totals.gross.is_none()
        && let Some(gross) = grosses.first()
    {
        // The largest: a sum is never less than its parts.
        let same = grosses[..strong.max(1)]
            .iter()
            .all(|g| g.value == gross.value);
        let largest = entries.iter().flat_map(|e| &e.amounts);
        let largest = largest.map(|a| a.value.abs()).max() == Some(gross.value.abs());
        let sure = gross.confident && if strong > 0 { same } else { largest };
        totals.gross = Some(value(gross, sure));
        let vat = vats.first().filter(|(vat, _)| {
            let net = gross.value - vat;
            by_rate.len() > 1 || by_rate.keys().any(|r| fits(net, *r, *vat))
        });
        if let Some((vat, at)) = vat {
            totals.vat = Some(Value {
                value: *vat,
                sure: sure && at.is_none_or(|a| a.confident),
                at: at.map(|a| a.at),
            });
            totals.net = Some(Value {
                value: gross.value - vat,
                sure: sure && at.is_none_or(|a| a.confident),
                at: None,
            });
        } else if tax_free && vats.iter().all(|(v, _)| v.is_zero()) {
            totals.net = Some(value(gross, sure));
            totals.vat = Some(Value {
                value: Decimal::ZERO,
                sure,
                at: None,
            });
        }
    }
    let Some(gross) = &totals.gross else {
        return totals;
    };
    totals.negative = gross.value < Decimal::ZERO;
    totals.due = dues.first().map(|a| value(a, a.confident)).or_else(|| {
        // Nothing said about payments: all of it.
        let paid = [
            "anzahlung",
            "bereitsbezahlt",
            "bereitsgezahlt",
            "abschlag",
            "prepaid",
        ];
        let part = entries
            .iter()
            .any(|e| paid.iter().any(|p| e.label.contains(p)));
        (!part).then(|| gross.clone())
    });
    if let (Some(net), Some(vat)) = (&totals.net, &totals.vat) {
        totals.rates = shares(&by_rate, net.value, vat.value);
    }
    totals
}

/// The amounts by rate, if they add up to the totals.
fn shares(
    by_rate: &BTreeMap<Decimal, (&Amount, Option<Decimal>)>,
    net: Decimal,
    vat: Decimal,
) -> Vec<Rate> {
    if vat.is_zero() {
        return vec![Rate {
            rate: Decimal::ZERO,
            net,
            vat,
        }];
    }
    let mut rates: Vec<Rate> = by_rate
        .iter()
        .filter(|(_, (vat, _))| !vat.value.is_zero())
        .map(|(rate, (vat, net))| Rate {
            rate: *rate,
            net: net.unwrap_or_default(),
            vat: vat.value,
        })
        .collect();
    if let [one] = rates.as_mut_slice() {
        one.net = net;
        if !fits(net, one.rate, vat) {
            return Vec::new();
        }
    }
    let sums = rates.iter().fold((Decimal::ZERO, Decimal::ZERO), |s, r| {
        (s.0 + r.net, s.1 + r.vat)
    });
    if sums == (net, vat) {
        rates
    } else {
        Vec::new()
    }
}

// ---- who -----------------------------------------------------------------

const LEGAL: &[&str] = &[
    "gmbh", "mbh", "ag", "kg", "kgaa", "ohg", "ug", "ek", "ekfm", "ekfr", "gbr", "ev", "eg", "se",
    "partg", "partgmbb", "ltd", "limited", "inc", "llc", "plc", "bv", "nv", "sa", "sarl", "sas",
    "srl", "spa", "sro", "aps", "ab", "oy", "sàrl", "spzoo", "corp",
];

/// Words that show what a document is, not who sent it.
fn is_title(k: &str) -> bool {
    k.is_empty()
        || kind_of_title(k).is_some()
        || k.starts_with("rechnung")
        || k.starts_with("seite")
}

/// A line cut at the marks a sender puts between name and address.
fn segments(words: &[Word]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, w) in words.iter().enumerate() {
        let mark = ["·", "•", "|", "-", "–", "*", "/", "∙", "+"].contains(&w.text.as_str());
        let comma = w.text.ends_with(',') || w.text.ends_with(';');
        if mark && i > from {
            out.push((from, i));
        } else if comma {
            out.push((from, i + 1));
        }
        if mark || comma {
            from = i + 1;
        }
    }
    if from < words.len() {
        out.push((from, words.len()));
    }
    out
}

fn has_post_code(words: &[&str]) -> bool {
    words.iter().any(|w| {
        let w = w.trim_start_matches("D-").trim_end_matches(',');
        w.len() == 5 && w.bytes().all(|b| b.is_ascii_digit())
    })
}

fn find_supplier(
    text: &Text<'_>,
    known: &Known,
    vat_id: Option<&str>,
    iban: Option<&str>,
) -> Option<Value<String>> {
    let own = key(&known.own.name);
    let is_own = |k: &str| !own.is_empty() && (k.contains(&own) || own.contains(k));
    // Where a name stands, if it does.
    let place = |name: &str| {
        let wanted = key(name);
        text.cells.iter().find_map(|c| {
            (0..c.words.len()).find_map(|from| {
                let mut joined = String::new();
                for to in from..c.words.len() {
                    joined.push_str(&key(&c.words[to].text));
                    if joined == wanted {
                        return c.place(from, to + 1);
                    }
                    if !wanted.starts_with(&joined) {
                        break;
                    }
                }
                None
            })
        })
    };
    let same = |a: &str, b: Option<&str>| !a.is_empty() && Some(a) == b;
    let met = known
        .suppliers
        .iter()
        .find(|s| same(&s.vat_id, vat_id) || same(&s.iban, iban));
    if let Some(s) = met {
        return Some(Value {
            value: s.name.clone(),
            sure: true,
            at: place(&s.name),
        });
    }
    let named = known.suppliers.iter().find_map(|s| {
        let long = key(&s.name).chars().count() >= 6;
        let at = place(&s.name).filter(|_| long)?;
        Some(Value {
            value: s.name.clone(),
            // Without its VAT ID or account it is the name alone.
            sure: vat_id.is_none() || s.vat_id.is_empty(),
            at: Some(at),
        })
    });
    if named.is_some() {
        return named;
    }

    struct Name {
        name: String,
        /// `GmbH`, `e.K.`: surely a business.
        legal: bool,
        at: Option<(usize, Area)>,
        times: usize,
        /// In a sender line: before an address.
        address: bool,
        confident: bool,
    }
    let mut names: Vec<(String, Name)> = Vec::new();
    for c in text.cells.iter().filter(|c| c.words.len() <= 24) {
        let texts = c.texts();
        let address = has_post_code(&texts);
        for (n, (from, to)) in segments(&c.words).into_iter().enumerate() {
            let legal = (from..to).rev().find(|i| {
                let bare = texts[*i].trim_matches(|c: char| ",;()".contains(c));
                // `AG`, not `ag`.
                let capital = bare.chars().next().is_some_and(char::is_uppercase)
                    || bare.starts_with("e.")
                    || bare == "mbH";
                capital && LEGAL.contains(&key(bare).as_str())
            });
            let bare = &texts[from..to];
            let sender = n == 0
                && address
                && bare.len() <= 6
                && !bare
                    .iter()
                    .any(|w| w.contains(|c: char| c.is_ascii_digit()));
            let end = match legal {
                Some(end) if end > from => end + 1,
                _ if sender => to,
                _ => continue,
            };
            // `der Nordpapier GmbH`
            let small = texts[from..end]
                .iter()
                .take_while(|w| w.chars().next().is_some_and(char::is_lowercase));
            let from = from + small.count();
            if from >= end {
                continue;
            }
            let name = texts[from..end].join(" ");
            let name = name.trim_end_matches([',', ';', ':']).to_string();
            let k = key(&name);
            let digits = name.chars().filter(char::is_ascii_digit).count();
            if is_own(&k)
                || is_title(&k)
                || k.chars().count() < 4
                || digits > 4
                || end - from > 8
                || name.starts_with("Inh")
                // `Bill to: …`, `Geschäftsführer: …`
                || name.contains(':')
                || name.contains('@')
                || ["bank", "sparkasse"].iter().any(|b| k.contains(b))
            {
                continue;
            }
            match names.iter_mut().find(|(other, _)| *other == k) {
                Some((_, seen)) => {
                    seen.times += 1;
                    seen.address |= address;
                    seen.confident |= c.confidence >= SURE;
                }
                None => names.push((
                    k,
                    Name {
                        name,
                        legal: legal.is_some(),
                        at: c.place(from, end),
                        times: 1,
                        address,
                        confident: c.confidence >= SURE,
                    },
                )),
            }
        }
    }
    // A name in a sender line is also a heading without a legal form.
    for (k, name) in &mut names {
        let alone = text.cells.iter().filter(|c| c.key() == *k).count();
        if alone > 0 && name.address {
            name.times = name.times.max(2);
        }
    }
    let best = names.iter().max_by_key(|(_, n)| {
        (
            n.legal,
            n.times.min(3) + 2 * usize::from(n.address),
            n.confident,
        )
    });
    if let Some((_, best)) = best {
        let rival = names
            .iter()
            .filter(|(_, n)| {
                (n.legal, n.address) == (best.legal, best.address) && n.times >= best.times
            })
            .count()
            > 1;
        return Some(Value {
            value: best.name.clone(),
            sure: best.confident && !rival && (best.times >= 2 || best.address),
            at: best.at,
        });
    }
    // The largest words at the top.
    let top = text.cells.iter().filter(|c| {
        let k = c.key();
        c.page == 0
            && c.middle < 0.22
            && c.words.len() <= 6
            && !is_own(&k)
            && !is_title(&k)
            && !c.text().contains([':', '%', '!', '?', '@'])
            && k.chars().filter(|c| c.is_alphabetic()).count() >= 4
    });
    let top = top.max_by(|a, b| a.area.h.total_cmp(&b.area.h))?;
    Some(Value {
        value: top.text(),
        sure: false,
        at: top.place(0, top.words.len()),
    })
}

fn find_vat_id(text: &Text<'_>, known: &Known) -> Option<Value<String>> {
    let mut found: Vec<(bool, Value<String>)> = Vec::new();
    for (i, c) in text.cells.iter().enumerate() {
        let texts = c.texts();
        for w in 0..texts.len() {
            let Some((id, n, valid)) = values::vat_id(&texts[w..]) else {
                continue;
            };
            let label = c.key();
            let near = |label: &str| {
                ["ust", "umsatzsteuer", "vat", "uid", "tva", "btw", "steuer"]
                    .iter()
                    .any(|l| label.contains(l))
            };
            let beside = text.cells[..i].iter().rev().take(12);
            let mut beside = beside.filter(|o| {
                (Text::same_row(o, c) && o.area.x < c.area.x)
                    || (o.page == c.page
                        && o.middle < c.middle
                        && o.middle > c.middle - 3.0 * c.area.h
                        && o.area.x < c.area.right()
                        && o.area.right() > c.area.x)
            });
            let neighbour = beside.find(|o| near(&o.key())).map(|o| o.key());
            let labelled = near(&label) || neighbour.is_some();
            // Any word can look like a foreign one.
            if id == known.own.vat_id.replace(' ', "") || (!labelled && !id.starts_with("DE")) {
                continue;
            }
            let theirs = |l: &str| {
                ["ihre", "kunde", "your", "customer"]
                    .iter()
                    .any(|w| l.contains(w))
            };
            let theirs = theirs(&label) || neighbour.as_deref().is_some_and(theirs);
            let value = Value {
                value: id,
                sure: valid && c.confidence >= 0.8,
                at: c.place(w, w + n),
            };
            found.push((theirs, value));
            break;
        }
    }
    let some = found.iter().any(|(theirs, _)| !theirs);
    let mut ids: Vec<Value<String>> = found
        .into_iter()
        .filter(|(theirs, _)| !(some && *theirs))
        .map(|(theirs, mut v)| {
            v.sure &= !theirs;
            v
        })
        .collect();
    // One whose check digit fits beats a misread copy of it.
    if ids.iter().any(|v| v.sure) {
        ids.retain(|v| v.sure);
    }
    agreed(ids)
}

fn find_iban(text: &Text<'_>, known: &Known) -> Option<Value<String>> {
    let own = known.own.iban.replace(' ', "");
    text.cells.iter().find_map(|c| {
        let texts = c.texts();
        (0..texts.len()).find_map(|w| {
            let (iban, n) = values::iban(&texts[w..])?;
            (iban != own).then(|| Value {
                value: iban,
                sure: true,
                at: c.place(w, w + n),
            })
        })
    })
}

fn find_reference(text: &Text<'_>) -> Option<Value<String>> {
    let labels = [
        "verwendungszweck",
        "zahlungsreferenz",
        "überweisungszweck",
        "paymentreference",
        "remittanceinformation",
    ];
    let place = *text.labels(&labels).first()?;
    let (cell, _, to) = place;
    // In the middle of a sentence only what looks like a number counts.
    let c = &text.cells[cell];
    let colon = c.words[to - 1].text.ends_with(':');
    let sentence = !colon && to < c.words.len();
    let found = text.after(place, |words| {
        if sentence {
            let at = words
                .iter()
                .position(|w| w.chars().any(|c| c.is_ascii_digit()))?;
            let (number, n, _) = number(&words[at..])?;
            return Some((number, at + n, true));
        }
        let value = words.join(" ");
        let value = value.trim().trim_end_matches('.').to_string();
        let useful = value.chars().any(|c| c.is_ascii_digit()) && value.chars().count() <= 140;
        useful.then_some((value, words.len(), true))
    })?;
    // The number alone, not the words before it.
    let at = found.at.map(|(page, area)| match sentence {
        true => {
            let word = c.words.iter().rev().find(|w| w.text.contains(&found.value));
            (page, word.map_or(area, |w| w.area))
        }
        false => (page, area),
    });
    Some(Value { at, ..found })
}

// ---- what ----------------------------------------------------------------

/// What a title says a document is.
fn kind_of_title(k: &str) -> Option<Kind> {
    use Other as O;
    let starts = |words: &[&str]| words.iter().any(|w| k.starts_with(w));
    if starts(&[
        "gutschrift",
        "rechnungskorrektur",
        "stornorechnung",
        "korrekturrechnung",
        "creditnote",
        "rechnunggutschrift",
    ]) {
        return Some(Kind::CreditNote);
    }
    if starts(&[
        "rechnungsnr",
        "rechnungsnummer",
        "rechnungsdatum",
        "rechnungsadresse",
    ]) {
        return None;
    }
    if starts(&[
        "rechnung",
        "invoice",
        "taxinvoice",
        "schlussrechnung",
        "abschlagsrechnung",
        "teilrechnung",
        "sammelrechnung",
        "monatsrechnung",
        "honorarrechnung",
        "lieferscheinrechnung",
    ]) {
        return Some(Kind::Invoice);
    }
    let other = if starts(&["lieferschein", "deliverynote", "packzettel", "packingslip"]) {
        O::DeliveryNote
    } else if starts(&[
        "angebotnr",
        "angebotsnummer",
        "angebota",
        "kostenvoranschlag",
        "quotation",
    ]) || ["angebot", "ihrangebot", "unserangebot", "offerte", "quote"].contains(&k)
        || (k.starts_with("angebot") && k.chars().any(|c| c.is_ascii_digit()))
    {
        O::Offer
    } else if starts(&[
        "auftragsbestätigung",
        "bestellbestätigung",
        "orderconfirmation",
    ]) {
        O::OrderConfirmation
    } else if k.contains("mahnung") && k.chars().count() < 24
        || starts(&["zahlungserinnerung", "paymentreminder"])
    {
        O::Reminder
    } else if starts(&[
        "allgemeinegeschäftsbedingungen",
        "allgemeineverkaufs",
        "allgemeineliefer",
        "allgemeineeinkaufs",
        "termsandconditions",
        "generalterms",
        "widerrufsbelehrung",
        "nutzungsbedingungen",
    ]) || k == "agb"
    {
        O::Terms
    } else if starts(&[
        "datenschutz",
        "privacynotice",
        "privacypolicy",
        "hinweisezumdatenschutz",
    ]) {
        O::Privacy
    } else if starts(&["preisliste", "pricelist"]) {
        O::PriceList
    } else if starts(&[
        "versandbestätigung",
        "ihrebestellungistunterwegs",
        "shippingconfirmation",
    ]) || k.contains("sendungsnummer")
    {
        O::Shipping
    } else {
        return None;
    };
    Some(Kind::Other(other))
}

struct Seen {
    /// Its number stands behind a label.
    numbered: bool,
    number: bool,
    gross: bool,
    negative: bool,
}

fn find_kind(text: &Text<'_>, seen: &Seen) -> (Kind, bool) {
    // Titles are short, and large.
    let titles: Vec<(f32, Kind)> = text
        .cells
        .iter()
        .filter(|c| c.page == 0 && c.middle < 0.6 && c.words.len() <= 7)
        .filter_map(|c| {
            let height = c.words.iter().map(|w| w.area.h).fold(0.0, f32::max);
            Some((height, kind_of_title(&c.key())?))
        })
        .collect();
    let highest = |wanted: fn(&Kind) -> bool| {
        let found = titles.iter().filter(|(_, k)| wanted(k));
        found.copied().max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let other = highest(|k| matches!(k, Kind::Other(_)));
    let invoice = highest(|k| *k == Kind::Invoice);
    let credit = highest(|k| *k == Kind::CreditNote);
    if let Some((height, kind)) = other
        && invoice.is_none_or(|(h, _)| h < 0.95 * height)
        && credit.is_none_or(|(h, _)| h < 0.95 * height)
        && !(seen.numbered && seen.gross)
    {
        return (kind, true);
    }
    if let Some((height, kind)) = credit
        && invoice.is_none_or(|(h, _)| h <= height)
    {
        // "Gutschrift" may also be a bill the customer writes: look at it.
        return (kind, seen.negative);
    }
    if invoice.is_some() || (seen.numbered && seen.gross) {
        return (Kind::Invoice, !seen.negative);
    }
    if seen.number && seen.gross {
        return (Kind::Invoice, false);
    }
    let all: String = text.cells.iter().map(Cell::key).collect();
    let advert = [
        "newsletter",
        "gutscheincode",
        "rabattcode",
        "jetztsparen",
        "nurbis",
        "aktionscode",
        "unsubscribe",
        "jetztbestellen",
        "sonderangebot",
    ];
    let kind = if advert.iter().any(|w| all.contains(w)) && !seen.gross {
        Other::Advert
    } else {
        Other::Unknown
    };
    (Kind::Other(kind), false)
}

/// The currency of the amounts, if there is only one other than the euro.
fn currency(text: &Text<'_>) -> String {
    let mut found = BTreeSet::new();
    for c in &text.cells {
        let texts = c.texts();
        for (i, w) in texts.iter().enumerate() {
            let code = match key(w).as_str() {
                _ if w.contains('€') => "EUR",
                _ if w.contains('$') => "USD",
                _ if w.contains('£') => "GBP",
                "eur" | "euro" => "EUR",
                "usd" => "USD",
                "gbp" => "GBP",
                "chf" => "CHF",
                "pln" => "PLN",
                "czk" => "CZK",
                "dkk" => "DKK",
                "sek" => "SEK",
                _ => continue,
            };
            // Next to an amount, or it is a word like any other.
            let near = i.saturating_sub(1)..(i + 2).min(texts.len());
            if texts[near].iter().any(|w| values::amount(w).is_some()) {
                found.insert(code);
            }
        }
    }
    match found.into_iter().collect::<Vec<_>>().as_slice() {
        [one] => (*one).into(),
        _ => "EUR".into(),
    }
}

/// Reads the values out of a document's text.
#[must_use]
pub fn suggest(document: &Document, known: &Known) -> Suggestion {
    let text = Text::new(document);
    let (number, numbered) = find_number(&text);
    let date = find_date(&text, number.as_ref());
    let due_date = find_due_date(&text, date.as_ref());
    let vat_id = find_vat_id(&text, known);
    let iban = find_iban(&text, known);
    let supplier = find_supplier(
        &text,
        known,
        vat_id.as_ref().map(|v| v.value.as_str()),
        iban.as_ref().map(|v| v.value.as_str()),
    );
    let all: String = text.cells.iter().map(Cell::key).collect();
    let tax_free = [
        "19ustg",
        "kleinunternehmer",
        "reversecharge",
        "steuerschuldnerschaft",
        "innergemeinschaftlichelieferung",
        "umsatzsteuerfrei",
        "steuerfrei",
    ]
    .iter()
    .any(|w| all.contains(w));
    let currency = currency(&text);
    let mut totals = find_totals(&text, tax_free);
    let hard_to_read = document.hard_to_read();
    let seen = Seen {
        numbered,
        number: number.is_some(),
        gross: totals.gross.is_some(),
        negative: totals.negative,
    };
    let (mut kind, mut kind_sure) = find_kind(&text, &seen);
    if hard_to_read && matches!(kind, Kind::Other(_)) {
        // Too little was read to say what it is not.
        (kind, kind_sure) = (Kind::Invoice, false);
    }
    if currency != "EUR" {
        totals = Totals::default();
    }
    let positive = |v: Option<Value<Decimal>>| {
        v.map(|v| Value {
            value: if totals.negative { -v.value } else { v.value },
            ..v
        })
    };
    let rates = totals
        .rates
        .iter()
        .map(|r| Rate {
            rate: r.rate,
            net: if totals.negative { -r.net } else { r.net },
            vat: if totals.negative { -r.vat } else { r.vat },
        })
        .collect();
    let first = text.cells.iter().find(|c| {
        let k = c.key();
        k.chars().filter(|c| c.is_alphabetic()).count() >= 3
    });
    let sender = supplier.as_ref().filter(|s| s.sure);
    let opening = sender
        .map(|s| s.value.clone())
        .or_else(|| first.map(Cell::text))
        .unwrap_or_default();
    Suggestion {
        kind,
        kind_sure,
        opening: opening.chars().take(80).collect(),
        hard_to_read,
        currency,
        supplier,
        vat_id,
        number,
        date,
        due_date,
        net: positive(totals.net),
        vat: positive(totals.vat),
        gross: positive(totals.gross),
        due: positive(totals.due),
        iban,
        reference: find_reference(&text),
        rates,
        turns: document.pages.iter().map(|p| p.turn).collect(),
    }
}
