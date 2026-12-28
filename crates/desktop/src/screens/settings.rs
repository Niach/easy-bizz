//! Einstellungen: the company, the tax adviser's numbers, the backup and
//! the recovery key. The tab for extensions is in [`super::extensions`].

use chrono::{Local, NaiveDate};
use eui_gpui::paint::natives::base64_encode;
use serde::{Deserialize, Serialize};
use serde_json::{json, to_value};

use super::extensions;
use super::setup::{key_lines, write_key};
use crate::backend::{Backend, ChartId, Company, FieldProblem, Result, UserError};
use crate::router::{Ask, OPEN, Request, Route, Tone, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("speichern", save),
    Route::asking("logo-waehlen", Ask::File, choose_logo),
    Route::new("logo-entfernen", remove_logo),
    Route::asking("sichern", Ask::Save, back_up),
    Route::asking("wiederherstellen", Ask::File, restore),
    Route::new("schluessel-zeigen", show_key),
    Route::asking("schluessel-speichern", Ask::Save, save_key),
    Route::new("erweiterung-hinzufuegen", extensions::add),
    Route::new("erweiterung-entfernen", extensions::remove),
    Route::new("postfach-verbinden", extensions::connect),
    Route::new("postfach-verwerfen", extensions::discard),
    Route::new("abrufen", extensions::fetch),
    Route::new("versand-verbinden", extensions::smtp_connect),
    Route::new("versand-verwerfen", extensions::smtp_discard),
    Route::new("versand-entfernen", extensions::smtp_remove),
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
    chart: ChartId,
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let settings = backend.settings()?;
    let text = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
    let next = backend.next_number()?;
    let chart = match settings.datev.chart {
        ChartId::Skr03 => "SKR03",
        ChartId::Skr04 => "SKR04",
    };
    // Empty while it can be chosen.
    let chart_note = if backend.chart_fixed()? {
        format!("Kontenrahmen: {chart}. Er steht seit dem ersten Export fest.")
    } else {
        String::new()
    };
    let form = Form {
        company: settings.company,
        datev: Numbers {
            consultant: text(settings.datev.consultant),
            client: text(settings.datev.client),
            chart: settings.datev.chart,
        },
        next_number: running(&next),
    };
    let today = Local::now().date_naive();
    let tab = request.at("/tab").as_str().unwrap_or("");
    let update = Update::new()
        .set("/tab", if tab.is_empty() { "firma" } else { tab })
        .set("/form", to_value(form).expect("plain values"))
        .set("/chart_note", chart_note)
        .set("/next", next)
        .set("/folder", backend.folder()?.display().to_string())
        .set("/backup_name", backup_name(today))
        .set("/backed_up", backed_up(backend, today)?)
        .set("/key", json!({"first": "", "second": ""}))
        .set("/state", "da");
    // The rest is there to work with, whatever is wrong with the logo.
    let update = match backend.logo() {
        Ok(logo) => update.set("/logo", picture(logo)),
        Err(e) => {
            update
                .set("/logo", "")
                .say(Tone::Warning, "Ihr Logo lässt sich nicht lesen.", e.detail)
        }
    };
    extensions::show(backend, update)
}

/// The most pixels a side of the logo gets on the screen.
const LOGO_PIXELS: u32 = 480;

/// A picture as a surface takes it; empty without one.
fn picture(logo: Option<Vec<u8>>) -> String {
    let small = logo.and_then(|l| zugferd::logo(&l, LOGO_PIXELS).ok());
    small.map_or(String::new(), |png| {
        format!("data:image/png;base64,{}", base64_encode(&png))
    })
}

/// Kept at once, so what else was typed stays as it is.
fn choose_logo(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.set_logo(file)?;
    Ok(Update::new()
        .set("/logo", picture(backend.logo()?))
        .done("Logo gespeichert"))
}

fn remove_logo(backend: &dyn Backend, _: &Request) -> Result<Update> {
    backend.remove_logo()?;
    Ok(Update::new().set("/logo", "").done("Logo entfernt"))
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
    settings.datev.chart = form.datev.chart;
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

pub(super) fn backup_name(today: NaiveDate) -> String {
    format!("easy-bizz Sicherung {today}.zip")
}

fn backed_up(backend: &dyn Backend, today: NaiveDate) -> Result<String> {
    Ok(match backend.last_backup()? {
        Some(at) => format!("Letzte Sicherung {}", extensions::moment(at, today)),
        None => "Noch keine Sicherung".into(),
    })
}

fn back_up(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let update = make_backup(backend, request)?;
    Ok(update.set("/backed_up", backed_up(backend, Local::now().date_naive())?))
}

pub(super) fn make_backup(backend: &dyn Backend, request: &Request) -> Result<Update> {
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
