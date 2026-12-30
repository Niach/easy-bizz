//! From a press to Rust and back: screen + event → handler → data.
//!
//! A surface names what happened (`Event("speichern")`); the screen's routes
//! say which [`Handler`] answers. A handler runs off the UI thread, calls
//! the [`Backend`] and returns an [`Update`]: values for the surface's data
//! model, a notice, the next screen. Its one way to fail is a [`UserError`],
//! which the shell shows above the screen.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::backend::{Area, Backend, FieldProblem, InvoiceId, Result, UserError};
use crate::lang::said;
use crate::screens::Screen;

/// The event every screen answers: it was opened, so load its data.
pub const OPEN: &str = "open";

/// The event a screen may answer: something was typed or chosen in a field.
/// Of several in a row only the last one runs.
pub const CHANGE: &str = "change";

/// The event of a field that has the keys now. The person does not wait for
/// the answer.
pub const FIELD: &str = "feld";

/// One thing that happened on a screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub screen: Screen,
    pub event: String,
    /// The event's context.
    pub values: Map<String, Value>,
    /// The surface's whole data as it was when the event happened: what was
    /// typed lives under `form`.
    pub data: Value,
    /// The files or the folder the person picked or dropped.
    pub paths: Vec<PathBuf>,
}

impl Request {
    pub fn new(screen: Screen, event: impl Into<String>) -> Self {
        Request {
            screen,
            event: event.into(),
            values: Map::new(),
            data: Value::Null,
            paths: Vec::new(),
        }
    }

    /// A text of the event's context.
    pub fn text(&self, name: &str) -> &str {
        self.values.get(name).and_then(Value::as_str).unwrap_or("")
    }

    /// A value of the surface's data, by JSON pointer.
    pub fn at(&self, path: &str) -> &Value {
        self.data.pointer(path).unwrap_or(&Value::Null)
    }

    /// The form as the handler's own type.
    pub fn form<T: DeserializeOwned>(&self) -> Result<T> {
        self.read(self.at("/form"))
    }

    /// An id or another value of the event's context.
    pub fn value<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        self.read(self.values.get(name).unwrap_or(&Value::Null))
    }

    fn read<T: DeserializeOwned>(&self, value: &Value) -> Result<T> {
        T::deserialize(value).map_err(|e| {
            eprintln!("{:?} {}: {e}", self.screen, self.event);
            UserError::new("Einige Angaben fehlen oder sind ungültig.")
                .detail("Bitte prüfen Sie die Eingaben.")
        })
    }
}

/// How a notice looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Done,
    Warning,
    Error,
}

/// Something the app says above the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub tone: Tone,
    pub title: String,
    pub detail: String,
    /// What the person can do about it.
    pub action: Option<Action>,
}

/// A button in a notice.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub label: &'static str,
    pub screen: Screen,
    pub event: &'static str,
    /// The event's context.
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    In,
    Out,
    /// As wide as there is room.
    Fit,
}

/// What happens to the page beside the form.
#[derive(Debug, Clone, PartialEq)]
pub enum Paper {
    Show {
        id: InvoiceId,
        /// On which page, the first is 0. Framed, and brought into view.
        place: Option<(usize, Area)>,
        /// From the top, also if it is on show already.
        top: bool,
        /// The document that probably comes after this one.
        next: Option<InvoiceId>,
    },
    /// To the top of a page.
    Turn(usize),
    Zoom(Zoom),
}

/// What a handler changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Update {
    pub data: Vec<(Cow<'static, str>, Value)>,
    pub notice: Option<Notice>,
    pub go: Option<Go>,
    /// The component that has the keys now, scrolled into view.
    pub focus: Option<String>,
    /// A component to scroll into view; the keys stay where they are.
    pub reveal: Option<String>,
    pub paper: Option<Paper>,
    /// An event of the same screen that follows, as if it was pressed.
    pub then: Option<&'static str>,
    /// A file for the system's own program to show.
    pub show: Option<PathBuf>,
    /// A page of ours for the browser.
    pub browse: Option<String>,
    /// The app ends for an update.
    pub leave: bool,
    /// The app speaks another language now.
    pub language: bool,
    /// Whether there is a bank account to show, once the data is open.
    pub bank: Option<bool>,
    /// Other data is open now: forget what every screen showed.
    pub restart: bool,
}

/// Another screen, and what it starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Go {
    pub screen: Screen,
    pub data: Vec<(Cow<'static, str>, Value)>,
}

impl Go {
    pub fn to(screen: Screen) -> Self {
        Go {
            screen,
            data: Vec::new(),
        }
    }

    pub fn with(mut self, path: impl Into<Cow<'static, str>>, value: impl Into<Value>) -> Self {
        self.data.push((path.into(), value.into()));
        self
    }
}

impl Update {
    pub fn new() -> Self {
        Update::default()
    }

    /// Writes `value` at a JSON pointer of the screen's data model.
    pub fn set(mut self, path: impl Into<Cow<'static, str>>, value: impl Into<Value>) -> Self {
        self.data.push((path.into(), value.into()));
        self
    }

    /// Says that it worked.
    pub fn done(self, text: impl Into<String>) -> Self {
        self.say(Tone::Done, text, "")
    }

    pub fn say(mut self, tone: Tone, title: impl Into<String>, detail: impl Into<String>) -> Self {
        self.notice = Some(Notice {
            tone,
            title: title.into(),
            detail: detail.into(),
            action: None,
        });
        self
    }

    /// A button in the notice.
    pub fn offer(mut self, action: Action) -> Self {
        if let Some(notice) = &mut self.notice {
            notice.action = Some(action);
        }
        self
    }

    /// Changes the page beside the form.
    pub fn paper(mut self, paper: Paper) -> Self {
        self.paper = Some(paper);
        self
    }

    pub fn reveal(mut self, id: impl Into<String>) -> Self {
        self.reveal = Some(id.into());
        self
    }

    /// Opens another screen.
    pub fn go(mut self, go: Go) -> Self {
        self.go = Some(go);
        self
    }

    /// Gives the keys to a component of the screen, by its id.
    pub fn focus(mut self, id: impl Into<String>) -> Self {
        self.focus = Some(id.into());
        self
    }

    /// Goes on with another event, which may ask for files first.
    pub fn then(mut self, event: &'static str) -> Self {
        self.then = Some(event);
        self
    }

    /// Every surface in the language that was just chosen.
    pub fn language(mut self) -> Self {
        self.language = true;
        self
    }

    pub fn restart(mut self) -> Self {
        self.restart = true;
        self
    }

    pub fn browse(mut self, url: String) -> Self {
        self.browse = Some(url);
        self
    }

    pub fn leave(mut self) -> Self {
        self.leave = true;
        self
    }

    pub fn show(mut self, file: PathBuf) -> Self {
        self.show = Some(file);
        self
    }
}

/// `/problems` as the fields read it: the message under the field's path.
pub fn problems(fields: &[FieldProblem]) -> Value {
    let mut by_field = BTreeMap::new();
    for p in fields {
        by_field
            .entry(p.field.clone())
            .or_insert_with(|| said(&p.message));
    }
    serde_json::to_value(by_field).expect("texts by text")
}

pub type Handler = fn(&dyn Backend, &Request) -> Result<Update>;

/// What the shell asks for before the handler runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Nothing,
    /// Files, from the system's dialog or dropped on the window.
    Files,
    /// One file.
    File,
    /// A folder.
    Folder,
    /// A file to write; the event's `name` is the name to suggest.
    Save,
}

#[derive(Debug, Clone, Copy)]
pub struct Route {
    pub event: &'static str,
    pub ask: Ask,
    pub run: Handler,
}

impl Route {
    pub const fn new(event: &'static str, run: Handler) -> Self {
        Route::asking(event, Ask::Nothing, run)
    }

    pub const fn asking(event: &'static str, ask: Ask, run: Handler) -> Self {
        Route { event, ask, run }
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
    let answer = std::panic::catch_unwind(run).unwrap_or_else(|_| {
        Err(UserError::new("Das hat leider nicht geklappt.")
            .detail("Ein unerwarteter Fehler ist aufgetreten. Bitte versuchen Sie es noch einmal."))
    });
    let bank = backend.has_bank().ok();
    answer.map(|update| Update { bank, ..update })
}
