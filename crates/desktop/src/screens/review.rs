//! Beleg prüfen: a plain PDF beside what the reader found in it. Nothing of
//! that counts until a person has confirmed it.
//!
//! What is uncertain stays marked until it is agreed to or changed, and a
//! place on the page belongs to every value.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json, to_value};

use super::{Screen, date, money, number};
use crate::backend::{
    Area, Backend, Details, FieldProblem, InvoiceId, InvoiceRow, Kind, Result, Status, Suggestion,
    UserError, Value, iban_is_valid, parse_date,
};
use crate::format::parse_amount;
use crate::lang::t;
use crate::router::{
    Action, Ask, CHANGE, FIELD, Go, OPEN, Paper, Request, Route, Tone, Update, problems,
};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, changed),
    Route::new(FIELD, focused),
    Route::new("weiter", next_field),
    Route::new("stimmt", agree),
    Route::new("blaettern", super::turn_page),
    Route::new("zoom", super::zoom),
    Route::new("original", show_original),
    Route::new("programm", other_program),
    Route::asking("speichern", Ask::Save, save_copy),
    Route::new("bestaetigen", confirm),
    Route::new("ueberspringen", skip),
    Route::new("ablegen", set_aside),
    Route::new("zurueckholen", take_back),
    Route::new("zurueck", back),
];

/// The fields in the order they are gone through.
pub(super) const FIELDS: [&str; 11] = [
    "partner",
    "vat_id",
    "number",
    "date",
    "due_date",
    "net",
    "vat",
    "gross",
    "due",
    "iban",
    "reference",
];
/// Without these there is nothing to book.
const REQUIRED: [&str; 6] = ["partner", "number", "date", "net", "vat", "gross"];
const AMOUNTS: [&str; 4] = ["net", "vat", "gross", "due"];

const INVOICE: &str = "rechnung";
const CREDIT_NOTE: &str = "gutschrift";

/// The way to a plain PDF, or to all that wait.
pub(super) fn at(wanted: &str, from: Screen) -> Go {
    Go::to(Screen::Review)
        .with("/wanted", wanted)
        .with("/from", from.id())
        .with("/state", "")
}

/// Which documents, and how far it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Round {
    ids: Vec<String>,
    at: usize,
    from: String,
    confirmed: usize,
    /// Of those, the ones accounting has a question about.
    unclear: usize,
    /// What was typed about the documents that were skipped.
    kept: BTreeMap<String, Sheet>,
}

/// One document as the person sees it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Sheet {
    /// The fields' text, and `kind`.
    form: BTreeMap<String, String>,
    /// What the reader is not certain of, as it read it.
    unsure: BTreeMap<String, String>,
    agreed: BTreeSet<String>,
}

impl Sheet {
    fn new(row: &InvoiceRow, s: Option<&Suggestion>) -> Self {
        let mut sheet = Sheet::default();
        for field in FIELDS.into_iter().chain(["kind"]) {
            sheet.form.insert(field.into(), String::new());
        }
        let Some(s) = s else {
            // Not read, or not readable: what is known from elsewhere.
            sheet.fill("partner", row.partner.clone(), true);
            sheet.fill("number", row.number.clone(), true);
            sheet.fill("date", row.date.map(date), true);
            return sheet;
        };
        let kind = match s.kind {
            Kind::Invoice => INVOICE,
            Kind::CreditNote => CREDIT_NOTE,
            Kind::Other(_) => "",
        };
        // A wrong direction would book the money the other way round.
        sheet.fill("kind", s.kind_sure.then(|| kind.to_string()), true);
        sheet.take("partner", &s.supplier, Clone::clone);
        sheet.take("vat_id", &s.vat_id, Clone::clone);
        sheet.take("number", &s.number, Clone::clone);
        sheet.take("date", &s.date, |d| date(*d));
        sheet.take("due_date", &s.due_date, |d| date(*d));
        sheet.take("net", &s.net, |a| typed(*a));
        sheet.take("vat", &s.vat, |a| typed(*a));
        sheet.take("gross", &s.gross, |a| typed(*a));
        sheet.take("due", &s.due, |a| typed(*a));
        sheet.take("iban", &s.iban, |i| super::invoice::iban(i));
        sheet.take("reference", &s.reference, Clone::clone);
        sheet
    }

    fn take<T>(&mut self, field: &str, value: &Option<Value<T>>, text: impl Fn(&T) -> String) {
        let sure = value.as_ref().is_none_or(|v| v.sure);
        self.fill(field, value.as_ref().map(|v| text(&v.value)), sure);
    }

    fn fill(&mut self, field: &str, text: Option<String>, sure: bool) {
        let text = text.unwrap_or_default();
        if !sure {
            self.unsure.insert(field.into(), text.clone());
        }
        self.form.insert(field.into(), text);
    }

    fn text(&self, field: &str) -> &str {
        self.form.get(field).map_or("", |t| t.trim())
    }

    fn credit(&self) -> bool {
        self.text("kind") == CREDIT_NOTE
    }

    /// Nobody has looked at it yet.
    fn uncertain(&self, field: &str) -> bool {
        // Both are away on a credit note.
        let shown = !(self.credit() && ["due", "due_date"].contains(&field));
        let read = self.unsure.get(field).map(|t| t.trim());
        shown && read == Some(self.text(field)) && !self.agreed.contains(field)
    }

    /// Either sign on a credit note: some print the minus, some do not.
    fn amount(&self, field: &str) -> Option<Decimal> {
        let text = self.text(field);
        match text.strip_prefix(['-', '−', '–']) {
            Some(rest) if self.credit() => parse_amount(rest),
            Some(rest) => parse_amount(rest).map(|a| -a),
            None => parse_amount(text),
        }
    }

    /// What is wrong with what is there. An empty field is not wrong, it is
    /// missing.
    fn wrong(&self, field: &str) -> Option<String> {
        if self.text(field).is_empty() {
            return None;
        }
        match field {
            "date" | "due_date" => parse_date(self.text(field))
                .is_none()
                .then(|| t("Bitte so eingeben: 31.12.2026").into()),
            "iban" => (!iban_is_valid(&compact(self.text(field))))
                .then(|| t("Die IBAN ist nicht richtig.").into()),
            _ if AMOUNTS.contains(&field) => {
                let Some(amount) = self.amount(field) else {
                    return Some(t("Das ist kein Betrag.").into());
                };
                if field != "gross" {
                    return None;
                }
                if amount.is_sign_negative() && !amount.is_zero() {
                    return Some(t("Eine Gutschrift? Dann bitte oben die Belegart ändern.").into());
                }
                let sum = self.amount("net")? + self.amount("vat")?;
                (sum != amount).then(|| tr!("Netto und MwSt. ergeben {}.", money(sum, "EUR")))
            }
            _ => None,
        }
    }

    fn missing(&self, field: &str) -> bool {
        REQUIRED.contains(&field) && self.text(field).is_empty()
    }

    fn details(&self) -> Option<Details> {
        let text = |field| self.text(field).to_string();
        let credit = self.credit();
        Some(Details {
            credit_note: credit,
            number: text("number"),
            date: parse_date(self.text("date"))?,
            due_date: parse_date(self.text("due_date")).filter(|_| !credit),
            partner: text("partner"),
            vat_id: text("vat_id"),
            net: self.amount("net")?,
            vat: self.amount("vat")?,
            due: self.amount("due").filter(|_| !credit),
            iban: text("iban"),
            reference: text("reference"),
        })
    }
}

/// Without the spaces people type and print it with.
fn compact(iban: &str) -> String {
    let letters = iban.chars().filter(|c| !c.is_whitespace());
    letters.collect::<String>().to_uppercase()
}

/// `1.273,82`, as one types it.
fn typed(amount: Decimal) -> String {
    let mut cents = amount.abs();
    cents.rescale(2);
    let whole = number(cents.trunc());
    format!(
        "{whole},{:02}",
        (cents.fract() * Decimal::ONE_HUNDRED).trunc()
    )
}

/// A field as the form names it.
fn name(field: &str) -> &'static str {
    match field {
        "partner" => t("Lieferant"),
        "vat_id" => t("USt-IdNr."),
        "number" => t("Nummer"),
        "date" => t("Rechnungsdatum"),
        "due_date" => t("Fällig am"),
        "net" => t("Netto (€)"),
        "vat" => t("MwSt. (€)"),
        "gross" => t("Brutto (€)"),
        "due" => t("Zu zahlen (€)"),
        "iban" => t("IBAN"),
        "reference" => t("Verwendungszweck"),
        _ => "",
    }
}

fn round(request: &Request) -> Round {
    serde_json::from_value(request.at("/round").clone()).unwrap_or_default()
}

fn sheet(request: &Request) -> Sheet {
    let part = |path| request.at(path).clone();
    let form = part("/form").as_object().cloned().unwrap_or_default();
    Sheet {
        form: form
            .into_iter()
            .map(|(k, v)| (k, v.as_str().unwrap_or("").to_string()))
            .collect(),
        unsure: serde_json::from_value(part("/unsure")).unwrap_or_default(),
        agreed: serde_json::from_value(part("/agreed")).unwrap_or_default(),
    }
}

fn id(request: &Request) -> Result<InvoiceId> {
    let round = round(request);
    let id = round.ids.get(round.at).and_then(|id| id.parse().ok());
    id.ok_or_else(|| UserError::new("Der Beleg wurde nicht gefunden."))
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    // Still open: back from the document on the whole window.
    if request.at("/state") == "da" {
        let id = id(request)?;
        let field = request.at("/field").as_str().unwrap_or("");
        return Ok(Update::new().paper(Paper::Show {
            id,
            place: place(backend.suggestion(id)?.as_ref(), field),
            top: false,
            next: None,
        }));
    }
    let before = round(request);
    let from = request.at("/from").as_str().unwrap_or("").to_string();
    let wanted = request.at("/wanted").as_str().unwrap_or("").to_string();
    let mut ids: Vec<String> = Vec::new();
    if from == Screen::Invoices.id() {
        // As in the list: the newest first.
        ids.extend(
            backend
                .queue()?
                .review
                .iter()
                .rev()
                .map(|id| id.to_string()),
        );
    }
    let at = ids.iter().position(|id| *id == wanted);
    if at.is_none() && !wanted.is_empty() {
        ids = vec![wanted];
    }
    let round = Round {
        ids,
        at: at.unwrap_or(0),
        from,
        kept: before.kept,
        ..Round::default()
    };
    show(backend, round)
}

/// The document whose turn it is; after the last one it goes back.
fn show(backend: &dyn Backend, mut round: Round) -> Result<Update> {
    let (id, detail) = loop {
        let Some(id) = round.ids.get(round.at) else {
            return finish(round);
        };
        let id: InvoiceId = id
            .parse()
            .map_err(|_| UserError::new("Der Beleg wurde nicht gefunden."))?;
        let detail = backend.invoice(id)?;
        let waits = matches!(detail.row.status, Status::Review | Status::SetAside);
        if waits && detail.content.is_none() && detail.row.gross.is_none() {
            break (id, detail);
        }
        round.at += 1;
    };
    let suggestion = backend.suggestion(id)?;
    let s = suggestion.as_ref();
    let sheet = match round.kept.get(&id.to_string()) {
        Some(kept) => kept.clone(),
        None => Sheet::new(&detail.row, s),
    };
    let several = round.ids.len() > 1;
    let currency = s.map_or("EUR", |s| s.currency.as_str());
    let foreign = match currency {
        "EUR" | "" => String::new(),
        other => tr!(
            "Der Beleg ist in {}. Bitte die Beträge in Euro eintragen.",
            other
        ),
    };
    let first = first_open(&sheet).unwrap_or("partner");
    let next = round.ids.get(round.at + 1).and_then(|id| id.parse().ok());
    Ok(judged(Update::new(), &sheet, first, false)
        .set("/form", to_value(&sheet.form).expect("texts"))
        .set("/unsure", to_value(&sheet.unsure).expect("texts"))
        .set("/agreed", to_value(&sheet.agreed).expect("texts"))
        .set(
            "/doc",
            json!({
                "file": detail.file.name,
                "count": if several { tr!("{} von {}", round.at + 1, round.ids.len()) } else { String::new() },
                "several": several,
                "hard": s.is_some_and(|s| s.hard_to_read),
                "foreign": foreign,
            }),
        )
        .set("/round", to_value(&round).expect("texts"))
        .set("/field", first)
        .set("/page", 0)
        .set("/pages", Json::Null)
        .set("/unshown", false)
        .set("/side", "angaben")
        .set("/state", "da")
        .paper(Paper::Show {
            id,
            place: place(s, first),
            top: true,
            next,
        })
        .focus(field_id(first)))
}

/// The component that takes the keys for a field.
fn field_id(field: &str) -> String {
    match field {
        "kind" => "kind.trigger".into(),
        field => format!("{field}.field"),
    }
}

/// The first one that needs the person.
fn first_open(sheet: &Sheet) -> Option<&'static str> {
    if sheet.text("kind").is_empty() {
        return Some("kind");
    }
    let open = |f: &str| sheet.missing(f) || sheet.uncertain(f) || sheet.wrong(f).is_some();
    FIELDS.into_iter().find(|f| open(f))
}

/// Where a value was read.
fn place(s: Option<&Suggestion>, field: &str) -> Option<(usize, Area)> {
    let s = s?;
    fn at<T>(v: &Option<Value<T>>) -> Option<(usize, Area)> {
        v.as_ref()?.at
    }
    match field {
        "partner" => at(&s.supplier),
        "vat_id" => at(&s.vat_id),
        "number" => at(&s.number),
        "date" => at(&s.date),
        "due_date" => at(&s.due_date),
        "net" => at(&s.net),
        "vat" => at(&s.vat),
        "gross" => at(&s.gross),
        "due" => at(&s.due),
        "iban" => at(&s.iban),
        "reference" => at(&s.reference),
        _ => None,
    }
}

/// The marks beside the fields and the messages under them. What is just
/// being typed is left alone, unless the person wants to go on (`all`).
fn judged(update: Update, sheet: &Sheet, typing: &str, all: bool) -> Update {
    let mut marks = BTreeMap::new();
    let mut wrong = Vec::new();
    let mut say = |field: &str, message: String| {
        wrong.push(FieldProblem {
            field: field.into(),
            message,
        });
    };
    if all && sheet.text("kind").is_empty() {
        say("kind", t("Bitte die Belegart wählen.").into());
    }
    for field in FIELDS {
        let mark = if sheet.missing(field) {
            "fehlt"
        } else if sheet.uncertain(field) {
            "unsicher"
        } else {
            ""
        };
        marks.insert(field, mark);
        match sheet.wrong(field) {
            Some(message) if all || field != typing => say(field, message),
            None if all && mark == "unsicher" => say(
                field,
                t("Bitte vergleichen. Wenn der Wert passt: „Stimmt“.").into(),
            ),
            _ => {}
        }
    }
    let credit = match sheet.amount("gross") {
        _ if !sheet.credit() => String::new(),
        Some(gross) => tr!("Guthaben {} · Keine Zahlung nötig", money(-gross, "EUR")),
        None => t("Guthaben · Keine Zahlung nötig").into(),
    };
    // In a small window it stands above the page.
    let compare = match name(typing) {
        "" => json!({"label": "", "value": ""}),
        label => json!({"label": label, "value": sheet.text(typing)}),
    };
    update
        .set("/compare", compare)
        .set("/marks", to_value(marks).expect("texts"))
        .set("/problems", problems(&wrong))
        .set("/credit", credit)
}

fn changed(_: &dyn Backend, request: &Request) -> Result<Update> {
    let typing = request.at("/field").as_str().unwrap_or("");
    Ok(judged(Update::new(), &sheet(request), typing, false))
}

/// The field that has the keys now: its place on the page comes into view.
fn focused(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let field = request.text("field");
    let id = id(request)?;
    let suggestion = backend.suggestion(id)?;
    let mut update = judged(Update::new(), &sheet(request), field, false);
    // What was said is still so: nothing has changed since.
    let before = request.at("/problems").as_object();
    let now = update.data.iter_mut().find(|(path, _)| path == "/problems");
    if let (Some(before), Some((_, Json::Object(now)))) = (before, now) {
        for (field, message) in before {
            now.entry(field).or_insert_with(|| message.clone());
        }
    }
    Ok(update
        .set("/field", field)
        .paper(Paper::Show {
            id,
            place: place(suggestion.as_ref(), field),
            top: false,
            next: None,
        })
        .reveal(format!("{field}_box")))
}

/// Enter goes on to the next field and never confirms anything.
fn next_field(_: &dyn Backend, request: &Request) -> Result<Update> {
    let sheet = sheet(request);
    let now = FIELDS.iter().position(|f| *f == request.text("field"));
    let mut later = FIELDS.iter().skip(now.map_or(0, |at| at + 1));
    let away = |f: &str| sheet.credit() && ["due", "due_date"].contains(&f);
    let next = later.find(|f| !away(f));
    let update = judged(Update::new(), &sheet, "", false);
    Ok(update.focus(next.map_or("confirm".into(), |f| field_id(f))))
}

/// The person has compared it: it is right as it was read.
fn agree(_: &dyn Backend, request: &Request) -> Result<Update> {
    let field = request.text("field");
    let mut sheet = sheet(request);
    sheet.agreed.insert(field.into());
    let next = first_open(&sheet).map_or("confirm".into(), field_id);
    Ok(judged(Update::new(), &sheet, "", false)
        .set("/agreed", to_value(&sheet.agreed).expect("texts"))
        .focus(next))
}

fn show_original(backend: &dyn Backend, request: &Request) -> Result<Update> {
    super::document::show(backend, id(request)?, Screen::Review)
}

fn other_program(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().show(backend.view_copy(id(request)?)?))
}

fn save_copy(backend: &dyn Backend, request: &Request) -> Result<Update> {
    super::document::save(backend, id(request)?, request)
}

/// The one way a read value starts to count.
fn confirm(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let sheet = sheet(request);
    if let Some(open) = first_open(&sheet) {
        return Ok(judged(Update::new(), &sheet, "", true)
            .set("/side", "angaben")
            .focus(field_id(open)));
    }
    let id = id(request)?;
    let details = sheet
        .details()
        .ok_or_else(|| UserError::new("Einige Angaben fehlen oder sind ungültig."))?;
    let status = match backend.confirm_details(id, &details) {
        Ok(status) => status,
        Err(e) if !e.fields.is_empty() => {
            let first = field_id(&e.fields[0].field);
            let update = judged(Update::new(), &sheet, "", true);
            return Ok(update
                .set("/problems", problems(&e.fields))
                .set("/side", "angaben")
                .focus(first));
        }
        Err(e) => return Err(e),
    };
    let mut round = round(request);
    round.kept.remove(&id.to_string());
    round.confirmed += 1;
    round.unclear += usize::from(status == Status::Review);
    round.at += 1;
    show(backend, round)
}

/// It stays as it is, with what was typed, until the next time.
fn skip(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut round = keep(backend, request)?;
    round.at += 1;
    show(backend, round)
}

/// Keeps what was typed for the way back.
fn keep(backend: &dyn Backend, request: &Request) -> Result<Round> {
    let mut round = round(request);
    let id = id(request)?;
    let sheet = sheet(request);
    let read = backend.suggestion(id)?;
    if sheet != Sheet::new(&backend.invoice(id)?.row, read.as_ref()) {
        round.kept.insert(id.to_string(), sheet);
    }
    Ok(round)
}

fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = id(request)?;
    let mut round = round(request);
    backend.sort_out(&[id], &[])?;
    let last = round.at + 1 >= round.ids.len();
    round.at += 1;
    let update = show(backend, round)?;
    // After the last one the list sums up.
    if last && update.notice.is_some() {
        return Ok(update);
    }
    let (screen, event) = match last {
        true => (Screen::Invoices, super::invoices::TAKE_BACK),
        false => (Screen::Review, "zurueckholen"),
    };
    let values = json!({"ids": [id]});
    Ok(update
        .done(t("Beiseitegelegt, wird nicht gebucht"))
        .offer(Action {
            label: t("Rückgängig"),
            screen,
            event,
            values: values.as_object().cloned().unwrap_or_default(),
        }))
}

fn take_back(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let ids: Vec<InvoiceId> = request.value("ids")?;
    backend.take_back(&ids)?;
    let mut round = keep(backend, request)?;
    let asked = |id: &String| ids.iter().any(|i| i.to_string() == *id);
    if let Some(at) = round.ids.iter().position(asked) {
        round.at = at;
    }
    show(backend, round)
}

fn back(backend: &dyn Backend, request: &Request) -> Result<Update> {
    finish(keep(backend, request)?)
}

/// Where it came from, and what became of it.
fn finish(round: Round) -> Result<Update> {
    let from = Screen::from_id(&round.from).unwrap_or_default();
    let last = round.ids.last().cloned().unwrap_or_default();
    let update = Update::new()
        .set("/round", to_value(&round).expect("texts"))
        .set("/state", "");
    if from != Screen::Invoices {
        // One document, on its way to be booked.
        let back = match from {
            Screen::Invoice => super::invoice::at(&last, Screen::Invoices),
            from => Go::to(from),
        };
        return Ok(match (round.confirmed, round.unclear) {
            (0, _) => update.go(back),
            (_, 0) => update.done(t("Gebucht")).go(back),
            _ => update.go(Go::to(Screen::Bookkeeping)
                .with("/wanted", last)
                .with("/stay", from == Screen::Bookkeeping)),
        });
    }
    let update = update.go(Go::to(from));
    let said = match round.confirmed {
        0 => return Ok(update),
        1 => t("1 Beleg bestätigt").to_string(),
        n => tr!("{} Belege bestätigt", n),
    };
    let open = match round.unclear {
        0 => return Ok(update.done(said)),
        1 => t("Bei 1 fehlt noch das Konto. Sie finden ihn unter „Zu klären“.").to_string(),
        n => tr!(
            "Bei {} fehlt noch das Konto. Sie finden sie unter „Zu klären“.",
            n
        ),
    };
    Ok(update.say(Tone::Done, said, open))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(kind: &str, amounts: [&str; 4]) -> Sheet {
        let mut sheet = Sheet::default();
        for (field, text) in [
            ("kind", kind),
            ("partner", "Nordpapier GmbH"),
            ("number", "R-2841"),
            ("date", "28.12.2026"),
        ] {
            sheet.fill(field, Some(text.into()), true);
        }
        for (field, text) in AMOUNTS.into_iter().zip(amounts) {
            sheet.fill(field, Some(text.into()), true);
        }
        sheet
    }

    #[test]
    fn amounts_read_as_typed() {
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        assert_eq!(typed(d("1273.8")), "1.273,80");
        assert_eq!(typed(d("-0.05")), "0,05");
        assert_eq!(parse_amount(&typed(d("1234567.89"))), Some(d("1234567.89")));
    }

    #[test]
    fn only_a_complete_and_certain_sheet_is_done() {
        let good = filled(INVOICE, ["180,00", "34,20", "214,20", ""]);
        assert_eq!(first_open(&good), None);
        assert_eq!(good.details().unwrap().due, None);
        let mut sheet = good.clone();
        sheet.form.insert("kind".into(), String::new());
        assert_eq!(first_open(&sheet), Some("kind"));
        let mut sheet = good.clone();
        sheet.form.insert("vat".into(), " ".into());
        assert_eq!(first_open(&sheet), Some("vat"));
        // Uncertain until it is agreed to or changed.
        let mut sheet = good.clone();
        sheet.fill("number", Some("R-2847".into()), false);
        assert_eq!(first_open(&sheet), Some("number"));
        let mut agreed = sheet.clone();
        agreed.agreed.insert("number".into());
        assert_eq!(first_open(&agreed), None);
        sheet.form.insert("number".into(), "R-2841".into());
        assert_eq!(first_open(&sheet), None);
    }

    #[test]
    fn totals_that_do_not_add_up_are_said() {
        let sheet = filled(INVOICE, ["180,00", "34,20", "214,00", ""]);
        assert_eq!(
            sheet.wrong("gross").as_deref(),
            Some("Netto und MwSt. ergeben 214,20\u{a0}€.")
        );
        assert_eq!(first_open(&sheet), Some("gross"));
        assert!(filled(INVOICE, ["x", "1", "2", ""]).wrong("net").is_some());
    }

    #[test]
    fn a_credit_note_takes_either_sign_and_asks_for_nothing() {
        let sheet = filled(CREDIT_NOTE, ["-180,00", "−34,20", "214,20", "214,20"]);
        assert_eq!(first_open(&sheet), None);
        let details = sheet.details().unwrap();
        assert!(details.credit_note);
        assert_eq!(details.net, Decimal::from(180));
        assert_eq!(details.due, None);
        // As an invoice it is the wrong way round.
        let sheet = filled(INVOICE, ["-180,00", "-34,20", "-214,20", ""]);
        assert!(sheet.wrong("gross").unwrap().contains("Belegart"));
    }
}
