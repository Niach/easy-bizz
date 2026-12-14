//! From a press to Rust and back: screen + event → handler → data.
//!
//! A surface names what happened (`Event("speichern")`); the screen's routes
//! say which [`Handler`] answers. A handler runs off the UI thread, calls
//! the [`Backend`] and returns an [`Update`]: values for the surface's data
//! model, a notice, the next screen. Its one way to fail is a [`UserError`],
//! which the shell shows above the screen.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::backend::{Backend, Result, UserError};
use crate::screens::Screen;

/// The event every screen answers: it was opened, so load its data.
pub const OPEN: &str = "open";

/// One thing that happened on a screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub screen: Screen,
    pub event: String,
    /// The event's context and, from a form, its fields by name. [`OPEN`]
    /// brings the surface's data as it was left.
    pub values: Map<String, Value>,
    /// The files or the folder the person picked or dropped.
    pub paths: Vec<PathBuf>,
}

impl Request {
    pub fn new(screen: Screen, event: impl Into<String>) -> Self {
        Request {
            screen,
            event: event.into(),
            values: Map::new(),
            paths: Vec::new(),
        }
    }

    /// The values as the handler's own type.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_value(Value::Object(self.values.clone())).map_err(|e| {
            eprintln!("{:?} {}: {e}", self.screen, self.event);
            UserError::new("Einige Angaben fehlen oder sind ungültig.")
                .detail("Bitte prüfen Sie die Eingaben.")
        })
    }
}

/// What a handler changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Update {
    pub data: Vec<(&'static str, Value)>,
    pub done: Option<String>,
    pub go: Option<Screen>,
}

impl Update {
    pub fn new() -> Self {
        Update::default()
    }

    /// Writes `value` at a JSON pointer of the screen's data model.
    pub fn set(mut self, path: &'static str, value: impl Into<Value>) -> Self {
        self.data.push((path, value.into()));
        self
    }

    /// Says that it worked.
    pub fn done(mut self, text: impl Into<String>) -> Self {
        self.done = Some(text.into());
        self
    }

    /// Opens another screen.
    pub fn go(mut self, screen: Screen) -> Self {
        self.go = Some(screen);
        self
    }
}

pub type Handler = fn(&dyn Backend, &Request) -> Result<Update>;

/// What the shell asks for before the handler runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Nothing,
    /// Files, from the system's dialog or dropped on the screen.
    Files,
    /// A folder to write to.
    Folder,
}

#[derive(Debug, Clone, Copy)]
pub struct Route {
    pub event: &'static str,
    pub ask: Ask,
    pub run: Handler,
}

impl Route {
    pub const fn new(event: &'static str, run: Handler) -> Self {
        Route {
            event,
            ask: Ask::Nothing,
            run,
        }
    }

    pub const fn files(event: &'static str, run: Handler) -> Self {
        Route {
            event,
            ask: Ask::Files,
            run,
        }
    }

    pub const fn folder(event: &'static str, run: Handler) -> Self {
        Route {
            event,
            ask: Ask::Folder,
            run,
        }
    }
}

/// Runs a request to its end. A panic in a handler is one failed action,
/// not the end of the app.
pub fn run(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(route) = request.screen.route(&request.event) else {
        eprintln!("{:?}: no route for {}", request.screen, request.event);
        return Err(UserError::new("Diese Aktion gibt es noch nicht."));
    };
    let run = std::panic::AssertUnwindSafe(|| (route.run)(backend, request));
    std::panic::catch_unwind(run).unwrap_or_else(|_| {
        Err(UserError::new("Das hat leider nicht geklappt.")
            .detail("Ein unerwarteter Fehler ist aufgetreten. Bitte versuchen Sie es noch einmal."))
    })
}
