//! The screens: each a surface (`surfaces/*.a2ui`, A2UI Express) and the
//! routes that answer its events.
//!
//! A surface keeps what was typed under `/form`. Every labelled field bound
//! there gets its message from `/problems` painted under it
//! ([`with_problems`]), so a surface never spells that out.

mod assign;
mod bank;
mod bookkeeping;
mod closing;
mod document;
mod extensions;
mod invoice;
mod invoices;
mod new_invoice;
mod online;
mod payments;
mod review;
mod settings;
mod setup;
mod sort_out;
mod till;
mod updates;

use chrono::NaiveDate;
use eui_core::express::{ExpressError, compile};
use eui_core::format::{Formatter, NumberOptions};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::{Value, json};

use crate::backend::{Backend, Result as Answer};
use crate::format::GermanFormatter;
use crate::lang::t;
use crate::router::{Paper, Request, Route, Update, Zoom};

pub use bank::STATEMENTS;
pub(crate) use bank::{READ_FOLDER, summary as statement_summary};
pub(crate) use document::BACK;
pub(crate) use extensions::summary as fetch_summary;
pub use invoices::IMPORT;
pub(crate) use online::{READ as READ_BANK, offer as bank_offer, waits as bank_waits};
pub(crate) use till::{EXPORTS, summary as closing_summary};
pub use updates::{DOWNLOAD, UPDATE, news as update_news};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Screen {
    /// Opens the data, or sets it up.
    Setup,
    #[default]
    Invoices,
    /// One invoice.
    Invoice,
    NewInvoice,
    Bookkeeping,
    /// One daily closing of the till.
    Closing,
    /// What the bank account says; there once there is one.
    Payments,
    Settings,
    /// One payment beside the open invoices.
    Assign,
    /// A plain PDF beside what it seems to say.
    Review,
    /// The PDFs that are probably no invoices.
    SortOut,
    /// A PDF on the whole window.
    Document,
}

impl Screen {
    pub const ALL: [Screen; 12] = [
        Screen::Setup,
        Screen::Invoices,
        Screen::Invoice,
        Screen::NewInvoice,
        Screen::Bookkeeping,
        Screen::Closing,
        Screen::Payments,
        Screen::Settings,
        Screen::Assign,
        Screen::Review,
        Screen::SortOut,
        Screen::Document,
    ];

    /// It has the whole window, without the navigation bar, and scrolls
    /// inside.
    pub fn full(self) -> bool {
        matches!(
            self,
            Screen::Review | Screen::SortOut | Screen::Document | Screen::Assign
        )
    }

    /// The fields of [`Screen::Review`].
    pub(crate) const REVIEWED: [&str; 11] = review::FIELDS;

    /// The ones the navigation bar always leads to, in its order.
    pub const TABS: [Screen; 4] = [
        Screen::Invoices,
        Screen::NewInvoice,
        Screen::Bookkeeping,
        Screen::Settings,
    ];

    /// Its surface id, its value in the navigation and its name on the
    /// command line.
    pub fn id(self) -> &'static str {
        match self {
            Screen::Setup => "einrichten",
            Screen::Invoices => "rechnungen",
            Screen::Invoice => "rechnung",
            Screen::NewInvoice => "neue-rechnung",
            Screen::Bookkeeping => "buchhaltung",
            Screen::Closing => "tagesabschluss",
            Screen::Payments => "zahlungen",
            Screen::Settings => "einstellungen",
            Screen::Assign => "zuordnen",
            Screen::Review => "pruefen",
            Screen::SortOut => "aussortieren",
            Screen::Document => "dokument",
        }
    }

    pub fn from_id(id: &str) -> Option<Screen> {
        Screen::ALL.into_iter().find(|s| s.id() == id)
    }

    fn surface(self) -> &'static str {
        match self {
            Screen::Setup => include_str!("../../surfaces/einrichten.a2ui"),
            Screen::Invoices => include_str!("../../surfaces/rechnungen.a2ui"),
            Screen::Invoice => include_str!("../../surfaces/rechnung.a2ui"),
            Screen::NewInvoice => include_str!("../../surfaces/neue-rechnung.a2ui"),
            Screen::Bookkeeping => include_str!("../../surfaces/buchhaltung.a2ui"),
            Screen::Closing => include_str!("../../surfaces/tagesabschluss.a2ui"),
            Screen::Payments => include_str!("../../surfaces/zahlungen.a2ui"),
            Screen::Assign => include_str!("../../surfaces/zuordnen.a2ui"),
            Screen::Settings => include_str!("../../surfaces/einstellungen.a2ui"),
            Screen::Review => include_str!("../../surfaces/pruefen.a2ui"),
            Screen::SortOut => include_str!("../../surfaces/aussortieren.a2ui"),
            Screen::Document => include_str!("../../surfaces/dokument.a2ui"),
        }
    }

    /// The surface as A2UI messages.
    pub fn messages(self) -> Result<Vec<Value>, ExpressError> {
        let mut messages = compile(self.surface(), self.id())?;
        messages.iter_mut().for_each(with_problems);
        Ok(messages)
    }

    pub fn routes(self) -> &'static [Route] {
        match self {
            Screen::Setup => setup::ROUTES,
            Screen::Invoices => invoices::ROUTES,
            Screen::Invoice => invoice::ROUTES,
            Screen::NewInvoice => new_invoice::ROUTES,
            Screen::Bookkeeping => bookkeeping::ROUTES,
            Screen::Closing => closing::ROUTES,
            Screen::Payments => payments::ROUTES,
            Screen::Assign => assign::ROUTES,
            Screen::Settings => settings::ROUTES,
            Screen::Review => review::ROUTES,
            Screen::SortOut => sort_out::ROUTES,
            Screen::Document => document::ROUTES,
        }
    }

    pub fn route(self, event: &str) -> Option<&'static Route> {
        self.routes().iter().find(|r| r.event == event)
    }
}

/// Where the message of a field bound to `path` is: `/form/customer/city`
/// reads `/problems/customer.city`, a field of a list's item (`price`) reads
/// the item's own `problems/price`.
fn problem_path(path: &str) -> Option<String> {
    match path.strip_prefix("/form/") {
        Some(field) => Some(format!("/problems/{}", field.replace('/', "."))),
        None if !path.starts_with('/') => Some(format!("problems/{path}")),
        None => None,
    }
}

/// Puts each field's message under it.
fn with_problems(message: &mut Value) {
    let Some(components) = message
        .pointer_mut("/createSurface/components")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut wraps = Vec::new();
    for c in components.iter() {
        let bound = |name: &str| c.pointer(&format!("/{name}/@path"))?.as_str();
        if !c["label"].is_string() && c["component"] != "Select" {
            continue;
        }
        let Some(id) = c["id"].as_str() else {
            continue;
        };
        // A range has two values and one message.
        let paths: Vec<Value> = ["value", "start", "end"]
            .into_iter()
            .filter_map(|name| problem_path(bound(name)?))
            .map(|path| json!({"@path": path}))
            .collect();
        let text = match paths.as_slice() {
            [] => continue,
            [one] => one.clone(),
            _ => json!({"@call": "coalesce", "args": {"values": paths}}),
        };
        wraps.push((id.to_string(), text, c.get("visible").cloned()));
    }
    let wrapped = |id: &mut Value| {
        if let Some(name) = id.as_str()
            && wraps.iter().any(|(w, ..)| w == name)
        {
            *id = format!("{name}_field").into();
        }
    };
    for c in components.iter_mut() {
        match &mut c["children"] {
            Value::Array(ids) => ids.iter_mut().for_each(wrapped),
            Value::Object(template) => {
                if let Some(id) = template.get_mut("componentId") {
                    wrapped(id);
                }
            }
            _ => {
                if let Some(c) = c.as_object_mut() {
                    c.remove("children");
                }
            }
        }
    }
    for (id, text, visible) in wraps {
        components.push(json!({
            "id": format!("{id}_problem"), "component": "Text", "variant": "caption",
            "tone": "danger", "live": "polite", "text": text,
            "visible": {"@call": "required", "args": {"value": text}},
        }));
        let mut field = json!({
            "id": format!("{id}_field"), "component": "Stack", "gap": "xs",
            "children": [id, format!("{id}_problem")],
        });
        // A hidden field takes its place in the column with it.
        if let Some(visible) = visible {
            field["visible"] = visible;
        }
        components.push(field);
    }
}

/// To the page before or after the one on show.
fn turn_page(_: &dyn Backend, request: &Request) -> Answer<Update> {
    let pages = request.at("/pages").as_u64().unwrap_or(1).max(1);
    let page = request.at("/page").as_u64().unwrap_or(0);
    let page = match request.text("way") {
        "back" => page.saturating_sub(1),
        _ => (page + 1).min(pages - 1),
    };
    Ok(Update::new().paper(Paper::Turn(page as usize)))
}

fn zoom(_: &dyn Backend, request: &Request) -> Answer<Update> {
    Ok(Update::new().paper(Paper::Zoom(match request.text("way") {
        "out" => Zoom::Out,
        "in" => Zoom::In,
        _ => Zoom::Fit,
    })))
}

/// A date as the surfaces take it, `null` when there is none.
fn day(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |d| d.to_string().into())
}

/// `28.01.2027`
fn date(date: NaiveDate) -> String {
    date.format("%d.%m.%Y").to_string()
}

/// `1.273,82 €`
fn money(value: Decimal, currency: &str) -> String {
    let value = value.to_f64().unwrap_or_default();
    GermanFormatter.currency(value, currency, NumberOptions::default())
}

/// A unit price may have more than two decimals: `0,0125 €`
fn unit_price(value: Decimal, currency: &str) -> String {
    let value = value.normalize();
    if value.scale() <= 2 {
        return money(value, currency);
    }
    let options = NumberOptions {
        decimals: Some(value.scale()),
        ..NumberOptions::default()
    };
    GermanFormatter.currency(value.to_f64().unwrap_or_default(), currency, options)
}

/// A number with the decimals it has: `2`, `1,5`, `1.250,125`.
fn number(value: Decimal) -> String {
    let value = value.normalize();
    let options = NumberOptions {
        decimals: Some(value.scale()),
        ..NumberOptions::default()
    };
    GermanFormatter.number(value.to_f64().unwrap_or_default(), options)
}

/// `19 %`
fn percent(rate: Decimal) -> String {
    format!("{}\u{a0}%", number(rate))
}

/// The UN/ECE units invoices use, in words; any other code as it is.
fn unit(code: &str) -> &str {
    match code {
        "C62" | "H87" | "EA" | "PCE" | "XPP" => t("Stück"),
        "HUR" => t("Std."),
        "MIN" => t("Min."),
        "DAY" => t("Tage"),
        "WEE" => t("Wochen"),
        "MON" => t("Monate"),
        "ANN" => t("Jahre"),
        "KGM" => "kg",
        "GRM" => "g",
        "TNE" => "t",
        "MTR" => "m",
        "KMT" => "km",
        "MTK" => "m²",
        "MTQ" => "m³",
        "LTR" => "l",
        "KWH" => "kWh",
        "LS" => t("pauschal"),
        "P1" => "%",
        "SET" => t("Set"),
        "PR" => t("Paar"),
        "XPK" | "XPA" => t("Packung"),
        code => code,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::router::{CHANGE, FIELD, OPEN};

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
            let mut fired = BTreeSet::new();
            messages.iter().for_each(|m| events(m, &mut fired));
            // The shell fires these, or the button in a notice.
            let routed: BTreeSet<String> = screen
                .routes()
                .iter()
                .map(|r| r.event.to_string())
                .filter(|e| {
                    let ours = [OPEN, CHANGE, FIELD, invoices::TAKE_BACK, payments::UNDO];
                    !ours.contains(&e.as_str())
                        && e != READ_FOLDER
                        && e != online::WAIT
                        && e != updates::LOOK
                })
                .collect();
            assert_eq!(fired, routed, "{}", screen.id());
            assert!(screen.route(OPEN).is_some());
        }
    }

    #[test]
    fn ids_read_back() {
        for screen in Screen::ALL {
            assert_eq!(Screen::from_id(screen.id()), Some(screen));
        }
        assert_eq!(Screen::from_id("gibt-es-nicht"), None);
    }

    #[test]
    fn problems_belong_to_their_fields() {
        let path = |p| problem_path(p).unwrap_or_default();
        assert_eq!(path("/form/customer/city"), "/problems/customer.city");
        assert_eq!(path("price"), "problems/price");
        assert_eq!(path("/month"), "");
    }

    #[test]
    fn numbers_read_german() {
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        assert_eq!(money(d("-1273.8"), "EUR"), "−1.273,80\u{a0}€");
        assert_eq!(unit_price(d("1234.56780"), "EUR"), "1.234,5678\u{a0}€");
        assert_eq!(unit_price(d("2.800"), "EUR"), "2,80\u{a0}€");
        assert_eq!(number(d("1250.500")), "1.250,5");
        assert_eq!(number(d("3.00")), "3");
        assert_eq!(percent(d("19.00")), "19\u{a0}%");
    }
}
