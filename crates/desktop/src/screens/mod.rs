//! The screens: each a surface (`surfaces/*.a2ui`, A2UI Express) and the
//! routes that answer its events. They are deliberately simple so far.

mod bookkeeping;
mod invoices;
mod new_invoice;
mod settings;

use chrono::NaiveDate;
use eui_core::express::{ExpressError, compile};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use crate::router::{Ask, Route};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Screen {
    #[default]
    Invoices,
    NewInvoice,
    Bookkeeping,
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 4] = [
        Screen::Invoices,
        Screen::NewInvoice,
        Screen::Bookkeeping,
        Screen::Settings,
    ];

    /// Its surface id, its value in the navigation and its name on the
    /// command line.
    pub fn id(self) -> &'static str {
        match self {
            Screen::Invoices => "rechnungen",
            Screen::NewInvoice => "neue-rechnung",
            Screen::Bookkeeping => "buchhaltung",
            Screen::Settings => "einstellungen",
        }
    }

    pub fn from_id(id: &str) -> Option<Screen> {
        Screen::ALL.into_iter().find(|s| s.id() == id)
    }

    fn surface(self) -> &'static str {
        match self {
            Screen::Invoices => include_str!("../../surfaces/rechnungen.a2ui"),
            Screen::NewInvoice => include_str!("../../surfaces/neue-rechnung.a2ui"),
            Screen::Bookkeeping => include_str!("../../surfaces/buchhaltung.a2ui"),
            Screen::Settings => include_str!("../../surfaces/einstellungen.a2ui"),
        }
    }

    /// The surface as A2UI messages.
    pub fn messages(self) -> Result<Vec<Value>, ExpressError> {
        compile(self.surface(), self.id())
    }

    pub fn routes(self) -> &'static [Route] {
        match self {
            Screen::Invoices => invoices::ROUTES,
            Screen::NewInvoice => new_invoice::ROUTES,
            Screen::Bookkeeping => bookkeeping::ROUTES,
            Screen::Settings => settings::ROUTES,
        }
    }

    pub fn route(self, event: &str) -> Option<&'static Route> {
        self.routes().iter().find(|r| r.event == event)
    }

    /// The route that takes files dropped anywhere on the screen.
    pub fn drop_route(self) -> Option<&'static Route> {
        self.routes().iter().find(|r| r.ask == Ask::Files)
    }
}

/// A date as the surfaces take it, `null` when there is none.
fn day(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |d| d.to_string().into())
}

/// An amount as the surfaces take it, `null` when there is none.
fn amount(value: Option<Decimal>) -> Value {
    value
        .and_then(|v| v.to_f64())
        .map_or(Value::Null, Value::from)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::router::OPEN;

    /// The `event.name` of every action in a compiled surface.
    fn events(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if let Some(name) = map.get("event").and_then(|e| e.get("name")) {
                    found.extend(name.as_str().map(String::from));
                }
                map.values().for_each(|v| events(v, found));
            }
            Value::Array(items) => items.iter().for_each(|v| events(v, found)),
            _ => {}
        }
    }

    #[test]
    fn every_event_has_a_route_and_every_route_an_event() {
        for screen in Screen::ALL {
            let messages = screen
                .messages()
                .unwrap_or_else(|e| panic!("{}: {e}", screen.id()));
            let mut fired = BTreeSet::from([OPEN.to_string()]);
            messages.iter().for_each(|m| events(m, &mut fired));
            let routed: BTreeSet<String> = screen.routes().iter().map(|r| r.event.into()).collect();
            assert_eq!(fired, routed, "{}", screen.id());
        }
    }

    #[test]
    fn ids_read_back() {
        for screen in Screen::ALL {
            assert_eq!(Screen::from_id(screen.id()), Some(screen));
        }
        assert_eq!(Screen::from_id("gibt-es-nicht"), None);
    }
}
