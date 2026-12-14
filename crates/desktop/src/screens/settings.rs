//! Einstellungen: the company and the tax adviser's numbers.

use serde_json::to_value;

use crate::backend::{Backend, Result, Settings};
use crate::router::{OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[Route::new(OPEN, open), Route::new("speichern", save)];

fn open(backend: &dyn Backend, _: &Request) -> Result<Update> {
    let settings = to_value(backend.settings()?).expect("settings are plain text");
    Ok(Update::new().set("/form", settings))
}

fn save(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.save_settings(&request.parse::<Settings>()?)?;
    Ok(Update::new().done("Einstellungen gespeichert"))
}
