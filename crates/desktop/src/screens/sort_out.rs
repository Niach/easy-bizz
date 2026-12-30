//! Vermutlich keine Rechnungen: what the reader takes for something else,
//! put aside in one go. Nothing is deleted.

use serde::{Deserialize, Serialize};
use serde_json::{json, to_value};

use super::Screen;
use crate::backend::{Backend, InvoiceId, Kind, Other, Result, UserError};
use crate::lang::t;
use crate::router::{Action, CHANGE, Go, OPEN, Request, Route, Tone, Update};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, changed),
    Route::new("alle", choose_all),
    Route::new("ansehen", look),
    Route::new("ablegen", set_aside),
    Route::new("zurueck", back),
];

/// One file as the list shows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    id: InvoiceId,
    file: String,
    /// The sender, or the first words.
    from: String,
    why: String,
    chosen: bool,
}

fn rows(request: &Request) -> Vec<Row> {
    // Left the last time the screen was open.
    if request.at("/state") != "da" {
        return Vec::new();
    }
    serde_json::from_value(request.at("/rows").clone()).unwrap_or_default()
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut list = Vec::new();
    // Back from a look at one of them: the choice stays.
    let before = rows(request);
    let chosen = |id: InvoiceId| before.iter().find(|r| r.id == id).map(|r| r.chosen);
    // As in the list: the newest first.
    for id in backend.queue()?.sort_out.into_iter().rev() {
        let Some(s) = backend.suggestion(id)? else {
            continue;
        };
        let Kind::Other(other) = s.kind else {
            continue;
        };
        list.push(Row {
            id,
            file: backend.invoice(id)?.file.name,
            from: s.supplier.map_or(s.opening, |v| v.value),
            why: why(other).into(),
            chosen: chosen(id).unwrap_or(other.harmless()),
        });
    }
    Ok(counted(&list)
        .set("/rows", to_value(&list).expect("plain values"))
        .set("/state", "da"))
}

/// How many are chosen, for the words and the box above the list.
fn counted(rows: &[Row]) -> Update {
    let chosen = rows.iter().filter(|r| r.chosen).count();
    Update::new()
        .set("/chosen", chosen)
        .set("/all", chosen == rows.len() && chosen > 0)
        .set("/some", chosen > 0 && chosen < rows.len())
}

fn changed(_: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(counted(&rows(request)))
}

/// All or none.
fn choose_all(_: &dyn Backend, request: &Request) -> Result<Update> {
    let mut rows = rows(request);
    let all = rows.iter().all(|r| r.chosen);
    rows.iter_mut().for_each(|r| r.chosen = !all);
    Ok(counted(&rows).set("/rows", to_value(&rows).expect("plain values")))
}

/// What speaks against an invoice.
fn why(other: Other) -> &'static str {
    match other {
        Other::Terms => t("Allgemeine Geschäftsbedingungen"),
        Other::DeliveryNote => t("Als Lieferschein bezeichnet"),
        Other::Advert => t("Werbeangebot"),
        Other::Shipping => t("Versandbestätigung"),
        Other::PriceList => t("Preisliste"),
        Other::Offer => t("Als Angebot bezeichnet"),
        Other::Privacy => t("Datenschutzhinweise"),
        Other::OrderConfirmation => t("Als Auftragsbestätigung bezeichnet"),
        Other::Reminder => t("Zahlungserinnerung"),
        Other::Unknown => t("Keine Angaben einer Rechnung gefunden"),
    }
}

fn look(backend: &dyn Backend, request: &Request) -> Result<Update> {
    super::document::show(backend, request.value("id")?, Screen::SortOut)
}

fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let (aside, keep): (Vec<Row>, Vec<Row>) = rows(request).into_iter().partition(|r| r.chosen);
    let ids = |rows: Vec<Row>| rows.iter().map(|r| r.id).collect::<Vec<InvoiceId>>();
    let (aside, keep) = (ids(aside), ids(keep));
    if aside.is_empty() {
        return Err(UserError::new("Es ist nichts ausgewählt."));
    }
    backend.sort_out(&aside, &keep)?;
    let title = match aside.len() {
        1 => t("1 Datei beiseitegelegt").to_string(),
        n => tr!("{} Dateien beiseitegelegt", n),
    };
    let rest = match keep.len() {
        0 => String::new(),
        1 => t("1 steht jetzt bei den Belegen zum Prüfen.").to_string(),
        n => tr!("{} stehen jetzt bei den Belegen zum Prüfen.", n),
    };
    let values = json!({"ids": aside});
    Ok(Update::new()
        .say(Tone::Done, title, rest)
        .offer(Action {
            label: t("Rückgängig"),
            screen: Screen::Invoices,
            event: super::invoices::TAKE_BACK,
            values: values.as_object().cloned().unwrap_or_default(),
        })
        .set("/state", "")
        .go(Go::to(Screen::Invoices)))
}

fn back(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().set("/state", "").go(Go::to(Screen::Invoices)))
}
