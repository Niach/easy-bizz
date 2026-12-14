//! Rechnungen: the list, and taking files in.

use serde_json::{Value, json};

use super::{amount, day};
use crate::backend::{Backend, Check, InvoiceRow, Result};
use crate::router::{OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[Route::new(OPEN, open), Route::files("importieren", import)];

fn open(backend: &dyn Backend, _: &Request) -> Result<Update> {
    let rows: Vec<Value> = backend.invoices()?.iter().map(row).collect();
    let state = if rows.is_empty() { "leer" } else { "liste" };
    Ok(Update::new().set("/state", state).set("/rows", rows))
}

fn import(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let count = backend.import(&request.paths)?;
    let done = match count {
        1 => "1 Rechnung importiert".into(),
        n => format!("{n} Rechnungen importiert"),
    };
    Ok(open(backend, request)?.done(done))
}

fn row(invoice: &InvoiceRow) -> Value {
    let (check, variant) = match invoice.check {
        Check::Valid => ("Gültig", "secondary"),
        Check::Notes => ("Mit Hinweisen", "outline"),
        Check::Invalid => ("Ungültig", "destructive"),
        Check::NoData => ("Nur PDF", "outline"),
    };
    json!({
        "id": invoice.id,
        "party": invoice.party,
        "number": invoice.number,
        "date": day(invoice.date),
        "due": day(invoice.due),
        "total": amount(invoice.total),
        "check": check,
        "variant": variant,
    })
}
