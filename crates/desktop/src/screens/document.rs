//! The PDF of an invoice, on the whole window. Another program gets a copy
//! only when the person asks for it.

use serde_json::{Value, json};

use super::Screen;
use crate::backend::{Backend, InvoiceId, Result, UserError};
use crate::lang::t;
use crate::router::{Ask, Go, OPEN, Paper, Request, Route, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("blaettern", super::turn_page),
    Route::new("zoom", super::zoom),
    Route::new("programm", other_program),
    Route::asking("speichern", Ask::Save, save_copy),
    Route::new(BACK, back),
];

/// Also Escape.
pub(crate) const BACK: &str = "zurueck";

/// Shows a document: a PDF here, anything else in the program that is made
/// for it.
pub(super) fn show(backend: &dyn Backend, id: InvoiceId, from: Screen) -> Result<Update> {
    let file = backend.invoice(id)?.file;
    if file.media_type != "application/pdf" {
        return Ok(Update::new().show(backend.view_copy(id)?));
    }
    let to = match from {
        Screen::Invoice => t("Rechnung"),
        Screen::Review => t("Beleg prüfen"),
        Screen::SortOut => t("Aussortieren"),
        _ => t("Rechnungen"),
    };
    Ok(Update::new().go(Go::to(Screen::Document)
        .with("/id", id.to_string())
        .with("/file", file.name)
        .with("/back", json!({"to": from.id(), "label": to}))
        .with("/fresh", true)
        .with("/page", 0)
        .with("/pages", Value::Null)
        .with("/unshown", false)))
}

fn id(request: &Request) -> Result<InvoiceId> {
    let id = request.at("/id").as_str().and_then(|id| id.parse().ok());
    id.ok_or_else(|| UserError::new("Die Rechnung wurde nicht gefunden."))
}

fn open(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = id(request)?;
    // Beside its form the document was open already: it goes on there.
    let from_form = request.at("/back/to") == Screen::Review.id();
    let top = request.at("/fresh") == true && !from_form;
    Ok(Update::new().set("/fresh", false).paper(Paper::Show {
        id,
        place: None,
        top,
        next: None,
    }))
}

fn other_program(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().show(backend.view_copy(id(request)?)?))
}

fn save_copy(backend: &dyn Backend, request: &Request) -> Result<Update> {
    save(backend, id(request)?, request)
}

/// The original, byte for byte, where the person wants it.
pub(super) fn save(backend: &dyn Backend, id: InvoiceId, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.save_copy(id, file)?;
    Ok(Update::new().done(crate::tr!("Gespeichert: {}", file.display())))
}

fn back(_: &dyn Backend, request: &Request) -> Result<Update> {
    let from = request.at("/back/to").as_str().and_then(Screen::from_id);
    Ok(Update::new().go(Go::to(from.unwrap_or_default())))
}
