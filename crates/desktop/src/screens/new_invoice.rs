//! Neue Rechnung: a form that saves itself as a draft, shows its totals
//! while it is filled in, and becomes an invoice when it is complete.

use std::collections::BTreeSet;

use chrono::{Local, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json, to_value};
use uuid::Uuid;

use super::{Screen, money, number, percent};
use crate::backend::{
    Backend, Customer, Draft, DraftLine, FieldProblem, IssueFormat, Preview, Result, TaxFree,
};
use crate::format::parse_amount;
use crate::router::{CHANGE, Go, OPEN, Request, Route, Update, problems};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, typed),
    Route::new("kunde", choose_customer),
    Route::new("position", add_line),
    Route::new("position-mehr", change_line),
    Route::new("zeitraum", switch_period),
    Route::new("steuersatz", choose_rate),
    Route::new("pruefen", check),
    Route::new("ausstellen", issue),
    Route::new("mehr", more),
    Route::new("einstellungen", to_settings),
];

/// The form: numbers and dates as they are typed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Form {
    id: Uuid,
    customer: Customer,
    date: Option<String>,
    delivery_date: Option<String>,
    /// Whether a period stands in place of the day.
    period: bool,
    period_start: Option<String>,
    period_end: Option<String>,
    /// Days to pay, as the option's value.
    payment: String,
    /// `zugferd` or `xrechnung`.
    format: String,
    /// The reason for 0 % as the core names it, or nothing.
    tax_free: String,
    order_reference: String,
    /// Whether the field for it is there.
    ordered: bool,
    note: String,
    lines: Vec<Line>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Line {
    key: String,
    name: String,
    description: String,
    /// Whether the field for it is there.
    described: bool,
    /// Empty is one, as the field shows: a 1 to type over gave 121.
    quantity: String,
    unit: String,
    price: String,
    /// Percent, as the option's value.
    rate: String,
}

impl Default for Line {
    fn default() -> Self {
        Line {
            key: Uuid::new_v4().to_string(),
            name: String::new(),
            description: String::new(),
            described: false,
            quantity: String::new(),
            unit: "C62".into(),
            price: String::new(),
            rate: "19".into(),
        }
    }
}

impl Default for Form {
    fn default() -> Self {
        Form {
            id: Uuid::nil(),
            customer: Customer::default(),
            date: None,
            delivery_date: Some(today().to_string()),
            period: false,
            period_start: None,
            period_end: None,
            payment: "14".into(),
            format: "zugferd".into(),
            tax_free: String::new(),
            order_reference: String::new(),
            ordered: false,
            note: String::new(),
            lines: vec![Line::default()],
        }
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn parse_date(text: &Option<String>) -> Option<NaiveDate> {
    text.as_deref()?.parse().ok()
}

/// What was typed as a number; a quantity may be negative.
fn parse_number(text: &str) -> Option<Decimal> {
    let text = text.trim();
    match text.strip_prefix(['-', '−']) {
        Some(rest) => parse_amount(rest).map(|n| -n),
        None => parse_amount(text),
    }
}

impl Form {
    /// The draft, and the fields that hold no number.
    fn draft(&self) -> (Draft, Vec<FieldProblem>) {
        let mut wrong = Vec::new();
        let lines = self.lines.iter().enumerate().map(|(i, l)| {
            let mut read = |field: &str, text: &str, missing: &str| {
                parse_number(text).unwrap_or_else(|| {
                    let message = if text.trim().is_empty() {
                        missing
                    } else {
                        "Das ist keine Zahl."
                    };
                    wrong.push(FieldProblem {
                        field: format!("lines.{i}.{field}"),
                        message: message.into(),
                    });
                    Decimal::ZERO
                })
            };
            DraftLine {
                name: l.name.clone(),
                description: l.description.clone(),
                quantity: match l.quantity.trim() {
                    "" => Decimal::ONE,
                    typed => read("quantity", typed, ""),
                },
                unit: l.unit.clone(),
                price: read("price", &l.price, "Der Preis fehlt."),
                vat_rate: l.rate.parse().unwrap_or_default(),
            }
        });
        let of_period = |day| parse_date(day).filter(|_| self.period);
        let draft = Draft {
            id: self.id,
            customer: self.customer.clone(),
            date: parse_date(&self.date),
            delivery_date: parse_date(&self.delivery_date).filter(|_| !self.period),
            period_start: of_period(&self.period_start),
            period_end: of_period(&self.period_end),
            payment_days: self.payment.parse().ok(),
            order_reference: self.order_reference.clone(),
            note: self.note.clone(),
            tax_free: serde_json::from_value::<TaxFree>(self.tax_free.clone().into()).ok(),
            lines: lines.collect(),
            format: if self.format == "xrechnung" {
                IssueFormat::XrechnungCii
            } else {
                IssueFormat::Zugferd
            },
        };
        (draft, wrong)
    }

    fn of(draft: &Draft) -> Form {
        Form {
            id: draft.id,
            customer: draft.customer.clone(),
            date: draft.date.map(|d| d.to_string()),
            delivery_date: draft.delivery_date.map(|d| d.to_string()),
            period: draft.period_start.is_some() || draft.period_end.is_some(),
            period_start: draft.period_start.map(|d| d.to_string()),
            period_end: draft.period_end.map(|d| d.to_string()),
            payment: draft.payment_days.unwrap_or(0).to_string(),
            format: match draft.format {
                IssueFormat::Zugferd => "zugferd".into(),
                _ => "xrechnung".into(),
            },
            tax_free: to_value(draft.tax_free)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default(),
            order_reference: draft.order_reference.clone(),
            ordered: !draft.order_reference.is_empty(),
            note: draft.note.clone(),
            lines: draft
                .lines
                .iter()
                .map(|l| Line {
                    name: l.name.clone(),
                    description: l.description.clone(),
                    described: !l.description.is_empty(),
                    quantity: if l.quantity == Decimal::ONE {
                        String::new()
                    } else {
                        number(l.quantity)
                    },
                    unit: l.unit.clone(),
                    price: price(l.price),
                    rate: l.vat_rate.normalize().to_string(),
                    ..Line::default()
                })
                .collect(),
        }
    }

    /// Whether there is anything worth keeping.
    fn is_empty(&self) -> bool {
        let c = &self.customer;
        let nothing = |texts: &[&String]| texts.iter().all(|t| t.trim().is_empty());
        nothing(&[&c.name, &c.street, &c.post_code, &c.city, &c.vat_id])
            && nothing(&[&self.note, &self.order_reference])
            && self
                .lines
                .iter()
                .all(|l| nothing(&[&l.name, &l.description, &l.price]))
    }

    fn without_vat(&self) -> bool {
        !self.lines.is_empty() && self.lines.iter().all(|l| l.rate == "0")
    }
}

/// A price with at least its cents.
fn price(value: Decimal) -> String {
    if value.is_zero() {
        return String::new();
    }
    let mut value = value.normalize();
    value.rescale(value.scale().max(2));
    value.to_string().replace('.', ",").replace('-', "−")
}

fn read(request: &Request) -> Result<Form> {
    request.form()
}

/// Coming back keeps what was typed; another draft or an empty form only
/// when asked for.
fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let wanted: Option<Uuid> = request
        .at("/wanted")
        .as_str()
        .and_then(|id| id.parse().ok());
    let drafts = backend.drafts()?;
    let update = Update::new().set("/wanted", "").set(
        "/small_business",
        backend.settings()?.company.small_business,
    );
    if let Some(draft) = wanted.and_then(|id| drafts.iter().find(|d| d.id == id)) {
        return fill(backend, update, Form::of(draft));
    }
    let typed = request.form::<Form>().ok();
    let there = typed.filter(|_| !request.at("/form/lines").is_null());
    match there {
        // What was typed, with what the settings say now.
        Some(form) => show(backend, request, update, &form),
        None => fill(backend, update, Form::default()),
    }
}

/// Puts a form on the screen as new.
fn fill(backend: &dyn Backend, update: Update, form: Form) -> Result<Update> {
    let update = update
        .set("/form", to_value(&form).expect("plain values"))
        .set("/tried", false)
        .set("/summary", "")
        .set("/rest", json!([]))
        .set("/asking", false)
        .set("/problems", json!({}));
    show(
        backend,
        &Request::new(Screen::NewInvoice, OPEN),
        update,
        &form,
    )
}

/// Saves what was typed and shows what follows from it.
fn typed(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let mut update = Update::new();
    if form.is_empty() && form.id.is_nil() {
        return show(backend, request, update, &form);
    }
    form.id = backend.save_draft(&form.draft().0)?;
    update = update.set("/form/id", form.id.to_string());
    show(backend, request, update, &form)
}

/// The totals, the suggestions, and once the person tried to issue it, what
/// is still missing.
fn show(backend: &dyn Backend, request: &Request, update: Update, form: &Form) -> Result<Update> {
    let (draft, wrong) = form.draft();
    let preview = backend.preview(&draft)?;
    let customers = backend.customers()?;
    let mut update = update
        .set("/sums", sums(&preview))
        .set("/without_vat", form.without_vat())
        .set("/xrechnung", form.format == "xrechnung")
        .set("/suggestions", suggestions(&customers, &form.customer.name));
    for (i, line) in form.lines.iter().enumerate() {
        update = update.set(format!("/form/lines/{i}/menu"), line_menu(form, line));
    }
    for (i, line) in preview.content.lines.iter().enumerate() {
        update = update.set(
            format!("/form/lines/{i}/total"),
            money(line.net.unwrap_or_default(), "EUR"),
        );
    }
    if request.at("/tried") == &Value::Bool(true) {
        update = mark(update, form, &all_problems(form, wrong, preview.problems));
    }
    Ok(update)
}

/// What can be done with a line besides filling it in.
fn line_menu(form: &Form, line: &Line) -> Value {
    let description = if line.described {
        "Beschreibung entfernen"
    } else {
        "Beschreibung hinzufügen"
    };
    let mut items = vec![json!({"label": description, "value": "beschreibung"})];
    if form.lines.len() > 1 {
        items.push(json!({"label": "Position entfernen", "value": "weg", "destructive": true}));
    }
    items.into()
}

/// Ours first: "Das ist keine Zahl." says more than "Der Preis fehlt."
/// And 0 % without a reason is one question, not one per line.
fn all_problems(
    form: &Form,
    mut ours: Vec<FieldProblem>,
    mut theirs: Vec<FieldProblem>,
) -> Vec<FieldProblem> {
    // The core cannot know which of the two is asked for.
    if form.period
        && let Some(p) = theirs.iter_mut().find(|p| p.field == "delivery_date")
    {
        p.field = "period_start".into();
        p.message = "Der Leistungszeitraum fehlt.".into();
    }
    if form.without_vat() && form.tax_free.is_empty() {
        let before = theirs.len();
        theirs.retain(|p| !p.field.ends_with(".vat_rate") && p.field != "tax_free");
        if theirs.len() < before {
            ours.push(FieldProblem {
                field: "tax_free".into(),
                message: "Bitte den Grund auswählen.".into(),
            });
        }
    }
    let known: BTreeSet<String> = ours.iter().map(|p| p.field.clone()).collect();
    ours.extend(theirs.into_iter().filter(|p| !known.contains(&p.field)));
    ours
}

/// The fields a person sees, by the core's name for them.
const FIELDS: [&str; 11] = [
    "customer.name",
    "customer.street",
    "customer.post_code",
    "customer.city",
    "customer.vat_id",
    "customer.email",
    "customer.buyer_reference",
    "delivery_date",
    "period_start",
    "period_end",
    "tax_free",
];

/// Puts every problem at its field, and those without one above the button.
fn mark(update: Update, form: &Form, found: &[FieldProblem]) -> Update {
    let mut update = update;
    let mut rest: Vec<&FieldProblem> = Vec::new();
    let mut lines: Vec<Map<String, Value>> = vec![Map::new(); form.lines.len()];
    for p in found {
        let place = p.field.strip_prefix("lines.").and_then(|rest| {
            let (line, field) = rest.split_once('.').unwrap_or((rest, "name"));
            Some((line.parse::<usize>().ok()?, field))
        });
        match place {
            Some((i, field)) if i < lines.len() => {
                let field = if field == "vat_rate" { "rate" } else { field };
                lines[i]
                    .entry(field.to_string())
                    .or_insert_with(|| p.message.clone().into());
            }
            _ if FIELDS.contains(&p.field.as_str()) => {}
            _ => rest.push(p),
        }
    }
    for (i, line) in lines.into_iter().enumerate() {
        update = update.set(format!("/form/lines/{i}/problems"), Value::Object(line));
    }
    let settings = rest.iter().any(|p| p.field.starts_with("company"));
    let rest: Vec<Value> = rest.iter().map(|p| json!({"text": p.message})).collect();
    let summary = match found.len() {
        0 => String::new(),
        1 => "Bitte prüfen Sie eine Angabe.".into(),
        n => format!("Bitte prüfen Sie {n} Angaben."),
    };
    update
        .set("/summary", summary)
        .set("/problems", problems(found))
        .set("/rest", rest)
        .set("/rest_in_settings", settings)
}

fn sums(preview: &Preview) -> Value {
    let mut sums = vec![json!({"label": "Netto", "value": money(preview.net, "EUR")})];
    for v in &preview.content.vat {
        let label = match &v.exemption {
            Some(reason) => reason.clone(),
            None => format!("Umsatzsteuer {}", percent(v.rate.unwrap_or_default())),
        };
        sums.push(json!({"label": label, "value": money(v.vat, "EUR")}));
    }
    json!({"lines": sums, "gross": money(preview.gross, "EUR")})
}

/// Known customers that could be meant; none once the name is complete.
fn suggestions(customers: &[Customer], typed: &str) -> Vec<Value> {
    let typed = typed.trim().to_lowercase();
    if customers.iter().any(|c| c.name.to_lowercase() == typed) {
        return Vec::new();
    }
    customers
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&typed))
        .take(5)
        .map(|c| json!({"name": c.name}))
        .collect()
}

fn choose_customer(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let name = request.text("name");
    if let Some(known) = backend.customers()?.into_iter().find(|c| c.name == name) {
        form.customer = known;
    }
    let customer = to_value(&form.customer).expect("plain values");
    rewrite(backend, request, form, |u| {
        u.set("/form/customer", customer)
    })
}

/// Saves a form the handler changed and writes the change to the screen.
fn rewrite(
    backend: &dyn Backend,
    request: &Request,
    mut form: Form,
    change: impl FnOnce(Update) -> Update,
) -> Result<Update> {
    if !form.is_empty() || !form.id.is_nil() {
        form.id = backend.save_draft(&form.draft().0)?;
    }
    let update = change(Update::new()).set("/form/id", form.id.to_string());
    show(backend, request, update, &form)
}

fn set_lines(backend: &dyn Backend, request: &Request, form: Form) -> Result<Update> {
    let lines = to_value(&form.lines).expect("plain values");
    let tax_free = form.tax_free.clone();
    rewrite(backend, request, form, |u| {
        u.set("/form/lines", lines).set("/form/tax_free", tax_free)
    })
}

fn add_line(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let rate = form.lines.last().map(|l| l.rate.clone());
    form.lines.push(Line {
        rate: rate.unwrap_or_else(|| "19".into()),
        ..Line::default()
    });
    set_lines(backend, request, form)
}

fn change_line(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let key = request.text("key");
    if request.text("what") == "weg" {
        form.lines.retain(|l| l.key != key);
        if form.lines.is_empty() {
            form.lines.push(Line::default());
        }
    } else if let Some(line) = form.lines.iter_mut().find(|l| l.key == key) {
        line.described = !line.described;
        line.description.clear();
    }
    set_lines(backend, request, form)
}

/// Between a day and a period. The one not shown is kept, but not used.
fn switch_period(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    form.period = !form.period;
    let period = form.period;
    rewrite(backend, request, form, |u| u.set("/form/period", period))
}

/// An invoice is without VAT as a whole or not at all: 0 % on one line is
/// 0 % on every line, and the reason is asked for once.
fn choose_rate(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let rate = request.text("rate").to_string();
    if rate == "0" {
        for line in &mut form.lines {
            line.rate = "0".into();
        }
    } else {
        for line in &mut form.lines {
            if line.key == request.text("key") || line.rate == "0" {
                line.rate = rate.clone();
            }
        }
        form.tax_free.clear();
    }
    set_lines(backend, request, form)
}

/// Everything, also the rules; then the last question.
fn check(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let (draft, wrong) = form.draft();
    let mut found = all_problems(&form, wrong, backend.preview(&draft)?.problems);
    if found.is_empty() {
        found = backend.check_draft(&draft)?;
    }
    form.id = backend.save_draft(&draft)?;
    let update = Update::new()
        .set("/form/id", form.id.to_string())
        .set("/tried", true);
    let update = mark(update, &form, &found);
    if !found.is_empty() {
        return Ok(update);
    }
    let preview = backend.preview(&draft)?;
    let question = format!(
        "Rechnung {} an {} über {}. Danach lässt sie sich nicht mehr ändern, nur stornieren.",
        preview.number,
        draft.customer.name.trim(),
        money(preview.gross, "EUR")
    );
    Ok(update.set("/question", question).set("/asking", true))
}

fn issue(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let form = read(request)?;
    let id = backend.save_draft(&form.draft().0)?;
    let invoice = backend.issue(id)?;
    let number = backend.invoice(invoice)?.row.number.unwrap_or_default();
    Ok(fill(backend, Update::new(), Form::default())?
        .done(format!("Rechnung {number} ausgestellt"))
        .go(super::invoice::at(&invoice.to_string(), Screen::Invoices)))
}

fn more(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let empty = fill(backend, Update::new(), Form::default())?;
    if request.text("what") != "weg" {
        // The draft stays in the list.
        return Ok(empty);
    }
    let form = read(request)?;
    if !form.id.is_nil() {
        backend.delete_draft(form.id)?;
    }
    Ok(empty.done("Entwurf gelöscht").go(Go::to(Screen::Invoices)))
}

fn to_settings(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().go(Go::to(Screen::Settings).with("/tab", "firma")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(price: &str, quantity: &str) -> Form {
        Form {
            lines: vec![Line {
                name: "Beratung".into(),
                price: price.into(),
                quantity: quantity.into(),
                ..Line::default()
            }],
            ..Form::default()
        }
    }

    #[test]
    fn a_draft_survives_the_form() {
        let (draft, wrong) = form("1.250,5", "-2").draft();
        assert_eq!(wrong, []);
        assert_eq!(draft.lines[0].price, Decimal::new(12505, 1));
        assert_eq!(draft.lines[0].quantity, Decimal::from(-2));
        let back = Form::of(&draft);
        assert_eq!(back.lines[0].price, "1250,50");
        assert_eq!(back.lines[0].quantity, "−2");
        assert_eq!(back.draft().0, draft);
    }

    #[test]
    fn a_draft_with_a_period_opens_with_its_fields() {
        let draft = Draft {
            period_start: "2026-11-02".parse().ok(),
            period_end: "2026-11-06".parse().ok(),
            order_reference: "B-4711".into(),
            lines: vec![DraftLine {
                description: "Mit Schleife".into(),
                ..DraftLine::default()
            }],
            ..Draft::default()
        };
        let mut form = Form::of(&draft);
        assert!(form.period && form.ordered && form.lines[0].described);
        let back = form.draft().0;
        assert_eq!(back.period_start, draft.period_start);
        assert_eq!(back.period_end, draft.period_end);
        assert_eq!(back.order_reference, draft.order_reference);
        assert_eq!(back.lines[0].description, "Mit Schleife");
        // The one that is not shown does not count.
        form.delivery_date = Some("2026-11-09".into());
        assert_eq!(form.draft().0.delivery_date, None);
        form.period = false;
        let day = form.draft().0;
        assert_eq!((day.period_start, day.period_end), (None, None));
        assert!(day.delivery_date.is_some());
        assert!(!Form::default().period && !Form::default().ordered);
    }

    #[test]
    fn what_is_no_number_is_said_at_its_field() {
        let (_, wrong) = form("zwölf", "viele").draft();
        let fields: Vec<&str> = wrong.iter().map(|p| p.field.as_str()).collect();
        assert_eq!(fields, ["lines.0.quantity", "lines.0.price"]);
        assert_eq!(wrong[1].message, "Das ist keine Zahl.");
        assert_eq!(form("5", "").draft().0.lines[0].quantity, Decimal::ONE);
    }

    #[test]
    fn an_untouched_form_is_not_worth_a_draft() {
        assert!(Form::default().is_empty());
        assert!(!form("", "1").is_empty());
    }

    #[test]
    fn suggestions_end_with_the_whole_name() {
        let known = |name: &str| Customer {
            name: name.into(),
            ..Customer::default()
        };
        let all = [known("Café Muster"), known("Muster Bau")];
        assert_eq!(suggestions(&all, "").len(), 2);
        assert_eq!(suggestions(&all, "muster b").len(), 1);
        assert_eq!(suggestions(&all, "Muster Bau").len(), 0);
    }
}
