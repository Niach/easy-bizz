//! Neue Rechnung: one form, one button.

use chrono::Local;
use serde_json::{Value, json};

use super::{Screen, day};
use crate::backend::{Backend, NewInvoice, Result};
use crate::router::{OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[Route::new(OPEN, open), Route::new("erstellen", create)];

/// Coming back to the screen keeps what was typed; a fresh form starts today.
fn open(_: &dyn Backend, request: &Request) -> Result<Update> {
    let typed = request.values.get("form").and_then(|f| f.get("date"));
    Ok(match typed.and_then(Value::as_str) {
        Some(date) if !date.is_empty() => Update::new(),
        _ => Update::new().set("/form", empty()),
    })
}

fn create(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let number = backend.create_invoice(&request.parse::<NewInvoice>()?)?;
    Ok(Update::new()
        .set("/form", empty())
        .done(format!("Rechnung {number} erstellt"))
        .go(Screen::Invoices))
}

fn empty() -> Value {
    json!({
        "customer": "",
        "date": day(Some(Local::now().date_naive())),
        "description": "",
        "net": "",
        "vat": "19",
    })
}
