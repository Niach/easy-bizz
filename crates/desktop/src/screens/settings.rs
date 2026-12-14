//! Einstellungen: the company, the tax adviser's numbers, the backup and
//! the recovery key. The tab for extensions is in [`super::extensions`].

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, to_value};

use super::extensions;
use super::setup::{key_lines, write_key};
use crate::backend::{Backend, Company, FieldProblem, Result, UserError};
use crate::router::{Ask, OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("speichern", save),
    Route::asking("sichern", Ask::Save, back_up),
    Route::asking("wiederherstellen", Ask::File, restore),
    Route::new("schluessel-zeigen", show_key),
    Route::asking("schluessel-speichern", Ask::Save, save_key),
    Route::new("erweiterung-hinzufuegen", extensions::add),
    Route::new("erweiterung-entfernen", extensions::remove),
    Route::new("postfach-verbinden", extensions::connect),
    Route::new("postfach-verwerfen", extensions::discard),
    Route::new("abrufen", extensions::fetch),
];

/// The form; the tax adviser's numbers as they are typed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Form {
    company: Company,
    datev: Numbers,
    /// The next invoice's running number.
    next_number: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Numbers {
    consultant: String,
    client: String,
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let settings = backend.settings()?;
    let text = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
    let next = backend.next_number()?;
    let form = Form {
        company: settings.company,
        datev: Numbers {
            consultant: text(settings.datev.consultant),
            client: text(settings.datev.client),
        },
        next_number: running(&next),
    };
    let today = Local::now().date_naive();
    let tab = request.at("/tab").as_str().unwrap_or("");
    let update = Update::new()
        .set("/tab", if tab.is_empty() { "firma" } else { tab })
        .set("/form", to_value(form).expect("plain values"))
        .set("/next", next)
        .set("/folder", backend.folder()?.display().to_string())
        .set("/backup_name", format!("easy-bizz Sicherung {today}.zip"))
        .set("/key", json!({"first": "", "second": ""}))
        .set("/state", "da");
    extensions::show(backend, update)
}

/// `RE-2027-0012` → `12`
fn running(number: &str) -> String {
    let digits = number
        .rsplit(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("");
    let plain = digits.trim_start_matches('0');
    if plain.is_empty() { digits } else { plain }.to_string()
}

fn save(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let form: Form = request.form()?;
    let mut settings = backend.settings()?;
    settings.company = form.company;
    let mut wrong = Vec::new();
    let mut read = |field: &str, text: &str| {
        let text = text.trim();
        let number = text.parse::<u32>().ok();
        if number.is_none() && !text.is_empty() {
            wrong.push(FieldProblem {
                field: field.into(),
                message: "Bitte nur Ziffern angeben.".into(),
            });
        }
        number
    };
    settings.datev.consultant = read("datev.consultant", &form.datev.consultant);
    settings.datev.client = read("datev.client", &form.datev.client);
    let next = read("next_number", &form.next_number);
    if !wrong.is_empty() {
        return Err(UserError::fields(wrong));
    }
    backend.save_settings(&settings)?;
    if let Some(next) = next
        && next.to_string() != running(&backend.next_number()?)
    {
        backend.set_next_number(next)?;
    }
    Ok(open(backend, request)?.done("Einstellungen gespeichert"))
}

fn back_up(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.backup(file)?;
    Ok(Update::new().done(format!("Sicherung gespeichert: {}", file.display())))
}

/// The backup becomes the open data; what was open stays where it is.
fn restore(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.restore(file)?;
    Ok(Update::new().done("Sicherung wiederhergestellt").restart())
}

fn show_key(backend: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().set("/key", key_lines(&backend.recovery_key()?)))
}

fn save_key(backend: &dyn Backend, request: &Request) -> Result<Update> {
    write_key(backend, request)?;
    Ok(Update::new().done("Wiederherstellungsschlüssel gespeichert"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_number_is_the_last_one() {
        assert_eq!(running("RE-2027-0012"), "12");
        assert_eq!(running("2027/0000"), "0000");
        assert_eq!(running("ohne"), "");
    }
}
