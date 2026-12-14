//! Buchhaltung: a month's postings, and handing them to the tax adviser.

use serde_json::{Value, json};

use super::{amount, day};
use crate::backend::{Backend, Month, PostingRow, Result, UserError};
use crate::format::GermanFormatter;
use crate::router::{OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("monat", choose),
    Route::folder("exportieren", export),
];

/// Shows the month that was open before, else the newest.
fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let months = backend.months()?;
    let before = request.values.get("month").and_then(Value::as_str);
    let Some(month) = months
        .iter()
        .find(|m| Some(m.as_str()) == before)
        .or(months.first())
    else {
        return Ok(Update::new().set("/state", "leer"));
    };
    let options: Vec<Value> = months
        .iter()
        .map(|m| json!({"value": m, "label": month_name(m)}))
        .collect();
    Ok(show(backend.month(month)?)
        .set("/months", options)
        .set("/month", month.as_str())
        .set("/state", "liste"))
}

fn choose(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(show(backend.month(month(request)?)?))
}

fn export(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(folder) = request.paths.first() else {
        return Err(UserError::new("Es wurde kein Ordner ausgewählt."));
    };
    let file = backend.export_datev(month(request)?, folder)?;
    Ok(Update::new().done(format!("Gespeichert: {}", file.display())))
}

fn month(request: &Request) -> Result<&str> {
    request
        .values
        .get("month")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| UserError::new("Bitte wählen Sie zuerst einen Monat aus."))
}

fn show(month: Month) -> Update {
    let rows: Vec<Value> = month.postings.iter().map(row).collect();
    Update::new().set("/rows", rows)
}

fn row(posting: &PostingRow) -> Value {
    json!({
        "id": posting.id,
        "date": day(Some(posting.date)),
        "text": posting.text,
        "account": posting.account,
        "contra": posting.contra_account,
        "amount": amount(Some(posting.amount)),
    })
}

/// `2027-01` → `Januar 2027`
fn month_name(id: &str) -> String {
    let options = eui_core::format::DateOptions {
        format: Some("MMMM yyyy".into()),
        ..Default::default()
    };
    let first = Value::from(format!("{id}-01"));
    eui_core::format::format_date_value(&GermanFormatter, &first, &options)
}
