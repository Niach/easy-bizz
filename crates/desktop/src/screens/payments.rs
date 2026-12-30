//! Zahlungen: what the bank account says, and which invoices it pays. Only
//! what the owner confirms counts.

use std::collections::HashMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::bank::{self, last_digits};
use super::{Screen, date, money, online};
use crate::backend::{
    Backend, Certainty, Filter, InvoiceId, Part, PaymentId, PaymentRow, PaymentState, Result,
    Transaction, UserError, Why,
};
use crate::lang::t;
use crate::router::{Action, Ask, CHANGE, Go, OPEN, Request, Route, Tone, Update};
use crate::tr;

/// The event that takes back what was just confirmed, from the notice.
pub(super) const UNDO: &str = "rueckgaengig";

pub const ROUTES: &[Route] = &[
    Route::new("bank-freigeben", approve_bank),
    Route::new(OPEN, open),
    Route::new(CHANGE, changed),
    Route::asking(bank::STATEMENTS, Ask::Files, bank::load),
    Route::asking("ordner-waehlen", Ask::Folder, bank::choose_folder),
    Route::new("konto-hinzufuegen", bank::accept),
    Route::new("konto-ablehnen", bank::refuse),
    Route::new("oeffnen", look),
    Route::new("bestaetigen", confirm),
    Route::new("alle-bestaetigen", confirm_all),
    Route::new("erledigte", show_done),
    Route::new("suche-loeschen", clear_search),
    Route::new(UNDO, undo),
];

/// So many rows at once; older ones are found by their name.
const MOST: usize = 200;

/// A match that needs no second look, as it is on show.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Clear {
    id: PaymentId,
    parts: Vec<Part<InvoiceId>>,
    name: String,
    number: String,
    amount: String,
}

/// `+860,00 €`, `−214,20 €`: on an account the sign says which way.
pub(super) fn signed(amount: Decimal, currency: &str) -> String {
    let plus = if amount > Decimal::ZERO { "+" } else { "" };
    format!("{plus}{}", money(amount, currency))
}

/// The other side, or at least what kind of payment it is.
pub(super) fn name(t: &Transaction) -> &str {
    let name = t.name.as_deref().or(t.kind.as_deref());
    name.unwrap_or(crate::lang::t("Ohne Namen"))
}

/// The numbers of the invoices, for as many as are asked for.
struct Numbers<'a> {
    backend: &'a dyn Backend,
    known: HashMap<InvoiceId, String>,
}

impl<'a> Numbers<'a> {
    fn new(backend: &'a dyn Backend) -> Result<Self> {
        let rows = backend.invoices(&Filter::default())?.into_iter();
        let known = rows.filter_map(|r| Some((r.id, r.number?))).collect();
        Ok(Numbers { backend, known })
    }

    fn of(&self, parts: &[Part<InvoiceId>]) -> String {
        let number = |p: &Part<InvoiceId>| match self.known.get(&p.id) {
            Some(number) => number.clone(),
            None => {
                let row = self.backend.invoice(p.id).ok();
                row.and_then(|d| d.row.number).unwrap_or_default()
            }
        };
        let all: Vec<String> = parts.iter().map(number).collect();
        all.join(", ")
    }
}

/// Which list a payment is in.
fn place(state: &PaymentState) -> &'static str {
    match state {
        PaymentState::Open(Some(_)) => "vorschlaege",
        PaymentState::Open(None) => "ohne",
        PaymentState::Invoices(_) | PaymentState::Other => "erledigt",
    }
}

/// Opened, or something was done: on to where there is something to do.
/// To the settings, where the conversation with the bank is.
fn approve_bank(_: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().go(online::at(request.value("id")?)))
}

pub(super) fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    list(backend, request, true)
}

fn changed(backend: &dyn Backend, request: &Request) -> Result<Update> {
    list(backend, request, false)
}

fn list(backend: &dyn Backend, request: &Request, move_on: bool) -> Result<Update> {
    let accounts = backend.bank_accounts()?;
    let wanted = request.at("/account").as_str().unwrap_or("");
    let one = accounts.iter().any(|a| a.iban == wanted);
    let wanted = if one { wanted } else { "" };
    let mut all = backend.payments()?;
    let empty = all.is_empty();
    all.retain(|p| wanted.is_empty() || p.account == wanted);

    let count = |list: &str| all.iter().filter(|p| place(&p.state) == list).count();
    let (suggested, without) = (count("vorschlaege"), count("ohne"));
    let mut shown = request.at("/shown").as_str().unwrap_or("vorschlaege");
    if move_on && shown != "erledigt" && count(shown) == 0 {
        shown = if suggested > 0 || without == 0 {
            "vorschlaege"
        } else {
            "ohne"
        };
    }
    let state = match (empty, suggested + without) {
        (true, _) => "leer",
        (false, 0) if shown != "erledigt" => "fertig",
        _ => "liste",
    };

    let text = request.at("/search").as_str().unwrap_or("").trim();
    let text = if shown == "vorschlaege" { "" } else { text }.to_lowercase();
    let has = |p: &&PaymentRow| {
        let t = &p.transaction;
        let name = name(t).to_lowercase();
        text.is_empty() || name.contains(&text) || t.reference.to_lowercase().contains(&text)
    };
    let numbers = Numbers::new(backend)?;
    let here: Vec<&PaymentRow> = all
        .iter()
        .filter(|p| place(&p.state) == shown)
        .filter(has)
        .collect();
    let rows: Vec<Value> = here.iter().take(MOST).map(|p| row(p, &numbers)).collect();
    let clear: Vec<Clear> = all.iter().filter_map(|p| clear(p, &numbers)).collect();
    let mut choices = vec![json!({"value": "", "label": t("Alle Konten")})];
    choices.extend(
        accounts
            .iter()
            .map(|a| json!({"value": a.iban, "label": bank::label(a)})),
    );
    Ok(Update::new()
        .set("/waiting", online::banner(backend)?)
        .set("/state", state)
        .set("/shown", shown)
        .set(
            "/counts",
            json!({"suggested": suggested, "without": without, "done": count("erledigt")}),
        )
        .set("/nothing", nothing(shown, &text))
        .set("/older", older(here.len()))
        .set("/rows", rows)
        .set(
            "/clear_label",
            tr!("{} sichere Vorschläge bestätigen", clear.len()),
        )
        .set("/clear", serde_json::to_value(clear).expect("plain values"))
        .set("/account", wanted)
        .set("/choices", choices)
        .set(
            "/account_name",
            match &accounts[..] {
                [one] => bank::label(one),
                _ => String::new(),
            },
        )
        .set("/several", accounts.len() > 1))
}

fn older(found: usize) -> &'static str {
    match found > MOST {
        true => t("Hier stehen die neuesten 200. Ältere finden Sie über die Suche."),
        false => "",
    }
}

fn nothing(shown: &str, text: &str) -> String {
    match shown {
        _ if !text.is_empty() => tr!("Keine Zahlungen für „{}“", text),
        "vorschlaege" => t("Keine Vorschläge").into(),
        "ohne" => t("Zu jeder Zahlung gibt es einen Vorschlag.").into(),
        _ => t("Noch nichts erledigt").into(),
    }
}

fn row(p: &PaymentRow, numbers: &Numbers<'_>) -> Value {
    let t = &p.transaction;
    let (title, small, action) = match &p.state {
        PaymentState::Open(Some(m)) => {
            let title = numbers.of(&m.parts);
            (title, why(&m.why, m.certainty), crate::lang::t("Prüfen"))
        }
        PaymentState::Open(None) => (
            String::new(),
            crate::lang::t("Nicht zugeordnet").into(),
            crate::lang::t("Öffnen"),
        ),
        PaymentState::Invoices(parts) => {
            (numbers.of(parts), String::new(), crate::lang::t("Öffnen"))
        }
        PaymentState::Other => (
            String::new(),
            crate::lang::t("Keine Rechnung").into(),
            crate::lang::t("Öffnen"),
        ),
    };
    let certain =
        matches!(&p.state, PaymentState::Open(Some(m)) if m.certainty == Certainty::Certain);
    json!({
        "id": p.id,
        "date": date(t.date),
        "name": name(t),
        "reference": reference(t),
        "amount": signed(t.amount, &t.currency),
        "title": title,
        "small": small,
        "certain": certain,
        "action": action,
    })
}

/// In one line; the kind of payment where nothing was written.
pub(super) fn reference(t: &Transaction) -> String {
    let words: Vec<&str> = t.reference.split_whitespace().collect();
    match (&t.kind, words.is_empty()) {
        (Some(kind), true) if t.name.is_some() => kind.clone(),
        _ => words.join(" "),
    }
}

fn clear(p: &PaymentRow, numbers: &Numbers<'_>) -> Option<Clear> {
    let PaymentState::Open(Some(m)) = &p.state else {
        return None;
    };
    (m.certainty == Certainty::Certain).then(|| Clear {
        id: p.id,
        parts: m.parts.clone(),
        name: name(&p.transaction).into(),
        number: numbers.of(&m.parts),
        amount: signed(p.transaction.amount, &p.transaction.currency),
    })
}

/// Only what was really found.
fn why(found: &[Why], certainty: Certainty) -> String {
    let has = |w| found.contains(&w);
    if has(Why::Less) {
        return t("Vielleicht eine Teilzahlung").into();
    }
    if has(Why::More) {
        return t("Mehr als offen ist").into();
    }
    if has(Why::Discount) {
        return t("Passt nach Abzug von Skonto").into();
    }
    if has(Why::CreditNote) {
        return t("Passt mit der Gutschrift").into();
    }
    if has(Why::Together) {
        return t("Passen zusammen zum Betrag").into();
    }
    let sure = certainty == Certainty::Certain;
    match (has(Why::Number), has(Why::Iban), has(Why::Name)) {
        (true, true, _) if sure => t("Nummer, Betrag und IBAN stimmen"),
        (true, _, true) if sure => t("Nummer, Betrag und Name stimmen"),
        // Another payment names the same invoice.
        (true, true, _) | (true, _, true) => t("Mehrere Zahlungen nennen sie"),
        (true, false, false) => t("Nummer und Betrag stimmen"),
        (false, true, _) => t("Betrag und IBAN stimmen"),
        (false, _, true) => t("Betrag und Name stimmen"),
        (false, false, false) => t("Nur der Betrag stimmt"),
    }
    .into()
}

fn look(_: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().go(super::assign::at(request.text("id"))))
}

fn shown(request: &Request) -> Vec<Clear> {
    serde_json::from_value(request.at("/clear").clone()).unwrap_or_default()
}

fn confirm(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id: PaymentId = request.value("id")?;
    let mut clear = shown(request);
    clear.retain(|c| c.id == id);
    settle(backend, request, clear)
}

fn confirm_all(backend: &dyn Backend, request: &Request) -> Result<Update> {
    settle(backend, request, shown(request))
}

fn settle(backend: &dyn Backend, request: &Request, clear: Vec<Clear>) -> Result<Update> {
    if clear.is_empty() {
        return Err(UserError::new("Es ist nichts ausgewählt."));
    }
    let ids: Vec<PaymentId> = clear.iter().map(|c| c.id).collect();
    let pairs: Vec<_> = clear.into_iter().map(|c| (c.id, c.parts)).collect();
    if let Err(e) = backend.settle_as_suggested(&pairs) {
        // The list as it is now, and why nothing was kept.
        let update = open(backend, request)?.set("/confirming", false);
        return Ok(update.say(Tone::Warning, e.title, e.detail));
    }
    let title = match ids.len() {
        1 => t("Zahlung zugeordnet").to_string(),
        n => tr!("{} Zahlungen zugeordnet", n),
    };
    let update = open(backend, request)?.set("/confirming", false);
    Ok(with_undo(update.done(title), &ids))
}

/// A button in the notice that takes it back.
pub(super) fn with_undo(update: Update, ids: &[PaymentId]) -> Update {
    let values = json!({"ids": ids});
    update.offer(Action {
        label: t("Rückgängig"),
        screen: Screen::Payments,
        event: UNDO,
        values: values.as_object().cloned().unwrap_or_default(),
    })
}

fn undo(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let ids: Vec<PaymentId> = request.value("ids")?;
    for id in ids {
        backend.unsettle(id)?;
    }
    open(backend, request)
}

fn show_done(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut request = request.clone();
    request.data["shown"] = "erledigt".into();
    changed(backend, &request)
}

fn clear_search(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut request = request.clone();
    request.data["search"] = "".into();
    let update = changed(backend, &request)?;
    Ok(update.set("/search", "").focus("search.field"))
}

/// `Blumen Beispiel · 2051`, also of an account that was taken off.
pub(super) fn account_label(backend: &dyn Backend, iban: &str) -> Result<String> {
    let accounts = backend.bank_accounts()?;
    Ok(match accounts.iter().find(|a| a.iban == iban) {
        Some(account) => bank::label(account),
        None => format!("{} · {}", t("Konto"), last_digits(iban)),
    })
}

/// The way to the payments, as they were left.
pub(super) fn at() -> Go {
    Go::to(Screen::Payments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_say_which_way_the_money_went() {
        assert_eq!(signed(Decimal::new(86000, 2), "EUR"), "+860,00\u{a0}€");
        assert_eq!(signed(Decimal::new(-850, 2), "EUR"), "−8,50\u{a0}€");
        assert_eq!(signed(Decimal::ZERO, "EUR"), "0,00\u{a0}€");
    }

    #[test]
    fn only_what_was_found_is_said() {
        let sure = Certainty::Certain;
        assert_eq!(
            why(&[Why::Number, Why::Amount, Why::Iban], sure),
            "Nummer, Betrag und IBAN stimmen"
        );
        let look = Certainty::Check;
        assert_eq!(why(&[Why::Amount], look), "Nur der Betrag stimmt");
        assert_eq!(
            why(&[Why::Number, Why::Name, Why::Less], look),
            "Vielleicht eine Teilzahlung"
        );
        assert_eq!(
            why(&[Why::Number, Why::Amount, Why::Iban], look),
            "Mehrere Zahlungen nennen sie"
        );
    }
}
