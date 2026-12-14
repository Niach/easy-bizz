//! The start: opens the data, or sets it up in one short form.

use serde_json::{Value, json};

use super::Screen;
use crate::backend::{Backend, Company, Result, Start, UserError};
use crate::router::{Ask, Go, OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("anlegen", create),
    Route::asking("schluessel-speichern", Ask::Save, save_key),
    Route::new("fertig", finish),
    Route::asking("ordner", Ask::Folder, open_folder),
    Route::asking("sicherung", Ask::File, open_backup),
    Route::new("entsperren", unlock),
    Route::new("zurueck", back),
    Route::new("nochmal", open),
];

fn open(backend: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(match backend.start() {
        Ok(start) => after(start),
        Err(e) => Update::new()
            .set("/error", json!({"title": e.title, "detail": e.detail}))
            .set("/state", "fehler"),
    })
}

fn after(start: Start) -> Update {
    match start {
        Start::Ready => Update::new().go(Go::to(Screen::Invoices)),
        Start::New => Update::new().set("/state", "neu"),
        Start::KeyNeeded => Update::new().set("/state", "entsperren"),
    }
}

fn create(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let company = Company {
        country: "DE".into(),
        ..request.form()?
    };
    let mut missing = Vec::new();
    for (field, value, message) in [
        ("name", &company.name, "Wie heißt Ihre Firma?"),
        (
            "street",
            &company.street,
            "Bitte Straße und Hausnummer angeben.",
        ),
        ("post_code", &company.post_code, "Bitte angeben."),
        ("city", &company.city, "Bitte den Ort angeben."),
    ] {
        if value.trim().is_empty() {
            missing.push(crate::backend::FieldProblem {
                field: field.into(),
                message: message.into(),
            });
        }
    }
    if !missing.is_empty() {
        // Inline messages leave the submit button clear on short screens.
        return Ok(Update::new().set("/problems", crate::router::problems(&missing)));
    }
    backend.create(&company).map_err(|mut e| {
        // The core names them from the settings' root.
        for p in &mut e.fields {
            p.field = p.field.trim_start_matches("company.").into();
        }
        e
    })?;
    Ok(Update::new()
        .set("/key", key_lines(&backend.recovery_key()?))
        .set("/state", "schluessel"))
}

/// The key on two lines: half of its groups each.
pub(super) fn key_lines(key: &str) -> Value {
    let groups: Vec<&str> = key.split('-').collect();
    let (first, second) = groups.split_at(groups.len().div_ceil(2));
    json!({"first": first.join(" "), "second": second.join(" ")})
}

/// What the person keeps: the key, and what it is for.
pub(super) fn write_key(backend: &dyn Backend, request: &Request) -> Result<()> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    let name = backend.settings()?.company.name;
    let key = backend.recovery_key()?;
    let text = format!(
        "easy-bizz: Wiederherstellungsschlüssel\n{name}\n\n{key}\n\n\
         Dieser Schlüssel öffnet Ihre Daten auf einem anderen Computer.\n\
         Bewahren Sie ihn sicher und getrennt vom Computer auf.\n\
         Wer ihn und Ihre Daten hat, kann alles lesen.\n"
    );
    std::fs::write(file, text).map_err(|e| {
        UserError::new("Der Schlüssel wurde nicht gespeichert.").detail(crate::backend::io_text(&e))
    })
}

fn save_key(backend: &dyn Backend, request: &Request) -> Result<Update> {
    write_key(backend, request)?;
    Ok(leave().done("Wiederherstellungsschlüssel gespeichert"))
}

fn finish(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(leave())
}

/// On to the app; the key does not stay behind on this screen.
fn leave() -> Update {
    Update::new()
        .set("/key", json!({"first": "", "second": ""}))
        .set("/form/key", "")
        .go(Go::to(Screen::Invoices))
}

fn open_folder(backend: &dyn Backend, request: &Request) -> Result<Update> {
    match request.paths.first() {
        Some(folder) => Ok(after(backend.open_folder(folder)?)),
        None => Err(UserError::new("Es wurde kein Ordner ausgewählt.")),
    }
}

fn open_backup(backend: &dyn Backend, request: &Request) -> Result<Update> {
    match request.paths.first() {
        Some(file) => Ok(after(backend.restore(file)?)),
        None => Err(UserError::new("Es wurde keine Datei ausgewählt.")),
    }
}

fn unlock(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.unlock(request.at("/form/key").as_str().unwrap_or(""))?;
    Ok(leave())
}

fn back(backend: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(after(backend.forget_locked()?).set("/form/key", ""))
}
