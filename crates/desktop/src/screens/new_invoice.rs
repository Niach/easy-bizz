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
use crate::lang::{said, t};
use crate::router::{CHANGE, Go, OPEN, Request, Route, Update, problems};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, typed),
    Route::new("kunde", choose_customer),
    Route::new("position", add_line),
    Route::new("position-mehr", change_line),
    Route::new("zeitraum", switch_period),
    Route::new("steuersatz", choose_rate),
    Route::new("ohne-steuer", all_without_vat),
    Route::new("pruefen", check),
    Route::new("adresse", choose_address),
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
    /// Percent, as the option's value; empty when it has to be chosen.
    rate: String,
    /// The last rate that was not 0, or nothing if nobody knows it.
    taxed: String,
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
            taxed: "19".into(),
        }
    }
}

impl Line {
    /// Something typed is no number, or the tax rate is still to be chosen.
    fn has_no_sum(&self, without_rate: bool) -> bool {
        let wrong = |text: &str| !text.trim().is_empty() && parse_number(text).is_none();
        wrong(&self.quantity) || wrong(&self.price) || (self.rate.is_empty() && !without_rate)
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
                rate_before: l.taxed.parse().ok().filter(|_| l.rate == "0"),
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
                    taxed: Some(l.vat_rate)
                        .filter(|r| !r.is_zero())
                        .or(l.rate_before)
                        .map_or(String::new(), |r| r.normalize().to_string()),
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
        .set("/address_kept", "")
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
    // Without every number there is no sum, rather than a wrong one.
    let small_business = backend.settings()?.company.small_business;
    let unknown = form.lines.iter().any(|l| l.has_no_sum(small_business));
    let totals = if unknown {
        json!({"lines": [], "gross": "–", "breakdown": "", "known": false})
    } else {
        sums(&preview)
    };
    let mut update = update
        .set("/sums", totals)
        .set("/without_vat", form.without_vat())
        .set("/xrechnung", form.format == "xrechnung")
        .set("/suggestions", suggestions(&customers, &form.customer.name));
    for (i, line) in form.lines.iter().enumerate() {
        update = update.set(format!("/form/lines/{i}/menu"), line_menu(form, line));
    }
    for (i, line) in preview.content.lines.iter().enumerate() {
        let typed = form.lines.get(i);
        let total = if typed.is_some_and(|l| l.has_no_sum(true)) {
            "–".into()
        } else {
            money(line.net.unwrap_or_default(), "EUR")
        };
        update = update.set(format!("/form/lines/{i}/total"), total);
    }
    if request.at("/tried") == &Value::Bool(true) {
        update = mark(update, form, &all_problems(form, wrong, preview.problems));
    }
    Ok(update)
}

/// What can be done with a line besides filling it in.
fn line_menu(form: &Form, line: &Line) -> Value {
    let description = if line.described {
        t("Beschreibung entfernen")
    } else {
        t("Beschreibung hinzufügen")
    };
    let mut items = vec![json!({"label": description, "value": "beschreibung"})];
    if form.lines.len() > 1 {
        items.push(json!({"label": t("Position entfernen"), "value": "weg", "destructive": true}));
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
                    .or_insert_with(|| said(&p.message).into());
            }
            _ if FIELDS.contains(&p.field.as_str()) => {}
            _ => rest.push(p),
        }
    }
    for (i, line) in lines.into_iter().enumerate() {
        update = update.set(format!("/form/lines/{i}/problems"), Value::Object(line));
    }
    let settings = rest.iter().any(|p| p.field.starts_with("company"));
    let rest: Vec<Value> = rest
        .iter()
        .map(|p| json!({"text": said(&p.message)}))
        .collect();
    let summary = match found.len() {
        0 => String::new(),
        1 => t("Bitte prüfen Sie eine Angabe.").into(),
        n => tr!("Bitte prüfen Sie {} Angaben.", n),
    };
    update
        .set("/summary", summary)
        .set("/problems", problems(found))
        .set("/rest", rest)
        .set("/rest_in_settings", settings)
}

/// The totals as the core calculates them, and how they come about:
/// `219,00 € + 14,28 € (7 %) + 2,85 € (19 %)`.
fn sums(preview: &Preview) -> Value {
    let mut breakdown = money(preview.net, "EUR");
    for v in &preview.content.vat {
        let rate = percent(v.rate.unwrap_or_default());
        breakdown.push_str(&format!(" + {} ({rate})", money(v.vat, "EUR")));
    }
    if preview.vat.is_zero() {
        breakdown.clear();
    }
    let mut sums = vec![json!({"label": t("Netto"), "value": money(preview.net, "EUR")})];
    for v in &preview.content.vat {
        let label = match &v.exemption {
            Some(reason) => reason.clone(),
            None => tr!("Umsatzsteuer {}", percent(v.rate.unwrap_or_default())),
        };
        sums.push(json!({"label": label, "value": money(v.vat, "EUR")}));
    }
    json!({
        "lines": sums,
        "gross": money(preview.gross, "EUR"),
        "breakdown": breakdown,
        "known": true,
    })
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
    let new = Line::default();
    form.lines.push(match form.lines.last() {
        Some(last) => Line {
            rate: last.rate.clone(),
            taxed: last.taxed.clone(),
            ..new
        },
        None => new,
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

/// An invoice is without VAT as a whole or not at all. So 0 % on one line
/// changes the others too, but only after the person has seen which; and with
/// another rate on one line, the others get back the rate they had.
fn choose_rate(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let rate = request.text("rate").to_string();
    let Some(at) = position(&form, request.text("key")) else {
        return Ok(Update::new());
    };
    if rate == "0" {
        let others = |(i, l): (usize, &Line)| i != at && l.rate != "0";
        if form.lines.iter().enumerate().any(others) {
            // Nothing changes before the answer.
            form.lines[at].rate = form.lines[at].taxed.clone();
            return ask_without_vat(backend, request, form);
        }
        form.lines[at].rate = rate;
        return set_lines(backend, request, form);
    }
    form.lines[at].taxed = rate.clone();
    form.lines[at].rate = rate;
    for line in form.lines.iter_mut().filter(|l| l.rate == "0") {
        // Empty if nobody knows it: better asked for than guessed.
        line.rate = line.taxed.clone();
    }
    form.tax_free.clear();
    set_lines(backend, request, form)
}

fn position(form: &Form, key: &str) -> Option<usize> {
    form.lines.iter().position(|l| l.key == key)
}

/// `form` with 0 % on every line; each keeps its own rate in mind.
fn without_vat(form: &Form) -> Form {
    let mut form = form.clone();
    for line in &mut form.lines {
        line.rate = "0".into();
    }
    form
}

fn ask_without_vat(backend: &dyn Backend, request: &Request, form: Form) -> Result<Update> {
    let (draft, wrong) = form.draft();
    let now = backend.preview(&draft)?;
    let then = backend.preview(&without_vat(&form).draft().0)?;
    let rate = |l: &Line| match l.rate.as_str() {
        "" => t("offen").to_string(),
        rate => format!("{rate}\u{a0}%"),
    };
    let rows: Vec<Value> = form
        .lines
        .iter()
        .zip(&now.content.lines)
        .enumerate()
        .map(|(i, (l, shown))| {
            let name = match l.name.trim() {
                "" => tr!("Position {}", i + 1),
                name => name.to_string(),
            };
            json!({"name": name, "from": rate(l), "net": money(shown.net.unwrap_or_default(), "EUR")})
        })
        .collect();
    let two = form.lines.len() == 2;
    let rates: BTreeSet<&str> = form.lines.iter().map(|l| l.rate.as_str()).collect();
    let mut rates: Vec<&str> = rates
        .into_iter()
        .filter(|r| !matches!(*r, "" | "0"))
        .collect();
    rates.sort_by_key(|r| r.parse::<u32>().ok());
    let rates: Vec<String> = rates.iter().map(|r| format!("{r}\u{a0}%")).collect();
    let asked = json!({
        "text": tr!(
            "{} Positionen ändern sich. Wählen Sie anschließend den Grund für 0\u{a0}%.",
            if two { t("Beide").to_string() } else { tr!("Alle {}", form.lines.len()) },
        ),
        "rows": rows,
        // An amount that is no number yet has no total to show.
        "from": if wrong.is_empty() { money(now.gross, "EUR") } else { String::new() },
        "to": money(then.gross, "EUR"),
        "keep": match rates.as_slice() {
            [one] => tr!("Mit „Zurück“ bleibt es bei {}.", one),
            several => tr!("Mit „Zurück“ bleiben {} erhalten.", several.join(t(" und "))),
        },
        "confirm": tr!("{} auf 0\u{a0}% setzen", if two { t("Beide") } else { t("Alle") }),
    });
    Ok(set_lines(backend, request, form)?
        .set("/zero", asked)
        .set("/zeroing", true))
}

fn all_without_vat(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let form = without_vat(&read(request)?);
    Ok(set_lines(backend, request, form)?.set("/zeroing", false))
}

/// Everything, also the rules; then the last questions.
fn check(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let kept = request.at("/address_kept").as_str().unwrap_or("");
    check_form(backend, read(request)?, kept)
}

fn check_form(backend: &dyn Backend, mut form: Form, kept: &str) -> Result<Update> {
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
    let gross = money(preview.gross, "EUR");
    let known = backend.customers()?;
    let customer = &form.customer;
    if let Some(last) = stored(customer, &known)
        && kept != fingerprint(customer)
        && doubtful(customer, last, &known)
    {
        return Ok(update
            .set("/addresses", addresses(customer, last, &known, &gross))
            .set("/address", "")
            .set("/addressing", true));
    }
    let mut question = tr!(
        "Rechnung {} an {} über {}. Danach lässt sie sich nicht mehr ändern, nur stornieren.",
        preview.number,
        customer.name.trim(),
        gross,
    );
    // A new name over the details of another customer: another one, or the
    // same with a new name. Only the person knows.
    if stored(customer, &known).is_none()
        && let Some(other) = known.iter().find(|c| shares(customer, c))
    {
        question.push_str(&tr!(
            "\n\nBitte prüfen: Adresse oder Kundendaten sind bisher die von {}.",
            other.name
        ));
    }
    Ok(update.set("/question", question).set("/asking", true))
}

// ---- whose address ---------------------------------------------------------

/// What was on the last invoice to the customer of this name.
fn stored<'a>(customer: &Customer, known: &'a [Customer]) -> Option<&'a Customer> {
    let name = customer.name.trim().to_lowercase();
    known.iter().find(|c| c.name.trim().to_lowercase() == name)
}

fn address(c: &Customer) -> String {
    let country = match c.country.trim() {
        "" | "DE" => String::new(),
        other => format!(", {other}"),
    };
    let (street, post_code, city) = (c.street.trim(), c.post_code.trim(), c.city.trim());
    format!("{street}, {post_code} {city}{country}")
}

/// What identifies a customer besides name and address.
fn details(c: &Customer) -> [&str; 4] {
    [&c.vat_id, &c.email, &c.buyer_reference, &c.contact].map(|d| d.trim())
}

/// Everything a choice of address was made for.
fn fingerprint(c: &Customer) -> String {
    format!(
        "{}\n{}\n{}",
        c.name.trim(),
        address(c),
        details(c).join("\n")
    )
}

/// Whether the two have the address or another detail in common.
fn shares(a: &Customer, b: &Customer) -> bool {
    let same = |(x, y): (&str, &str)| !x.is_empty() && x == y;
    (!a.street.trim().is_empty() && address(a) == address(b))
        || details(a).into_iter().zip(details(b)).any(same)
}

/// Whether what was typed may belong to somebody else: another address than
/// last time, or a detail of another customer.
fn doubtful(typed: &Customer, last: &Customer, known: &[Customer]) -> bool {
    address(typed) != address(last) || (0..4).any(|i| foreign(typed, last, known, i))
}

fn foreign(typed: &Customer, last: &Customer, known: &[Customer], detail: usize) -> bool {
    let value = details(typed)[detail];
    let of_other = |c: &Customer| c.name != last.name && details(c)[detail] == value;
    !value.is_empty() && value != details(last)[detail] && known.iter().any(of_other)
}

/// The customer as on the last invoice, with what was added since.
fn as_last_time(typed: &Customer, last: &Customer, known: &[Customer]) -> Customer {
    let mut customer = last.clone();
    let fields = [
        (&mut customer.vat_id, &typed.vat_id),
        (&mut customer.email, &typed.email),
        (&mut customer.buyer_reference, &typed.buyer_reference),
        (&mut customer.contact, &typed.contact),
    ];
    for (i, (kept, new)) in fields.into_iter().enumerate() {
        if kept.is_empty() && !foreign(typed, last, known, i) {
            kept.clone_from(new);
        }
    }
    customer
}

fn addresses(typed: &Customer, last: &Customer, known: &[Customer], gross: &str) -> Value {
    let last_time = as_last_time(typed, last, known);
    let more = |c: &Customer| {
        let shown = details(c).into_iter().filter(|d| !d.is_empty());
        shown.collect::<Vec<_>>().join(" · ")
    };
    let differ = details(typed) != details(&last_time);
    let what = if address(typed) == address(last) {
        t("Die Angaben im Entwurf weichen vom letzten Beleg ab.")
    } else {
        t("Die Adresse im Entwurf weicht vom letzten Beleg ab.")
    };
    json!({
        "who": format!("{} · {gross}", last.name),
        "text": what,
        "options": [
            {"value": "entwurf", "label": t("Im Entwurf"), "address": address(typed),
             "more": if differ { more(typed) } else { String::new() }},
            {"value": "zuletzt", "label": tr!("Zuletzt für {} verwendet", last.name),
             "address": address(last),
             "more": if differ { more(&last_time) } else { String::new() }},
        ],
    })
}

/// The address the person chose; then on with the check.
fn choose_address(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut form = read(request)?;
    let known = backend.customers()?;
    match request.at("/address").as_str() {
        Some("entwurf") => {}
        Some("zuletzt") => {
            if let Some(last) = stored(&form.customer, &known) {
                form.customer = as_last_time(&form.customer, last, &known);
            }
        }
        _ => return Ok(Update::new()),
    }
    let kept = fingerprint(&form.customer);
    let mut update = Update::new()
        .set("/addressing", false)
        .set("/address_kept", kept.clone())
        .set(
            "/form/customer",
            to_value(&form.customer).expect("plain values"),
        );
    update.data.extend(check_form(backend, form, &kept)?.data);
    Ok(update)
}

fn issue(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let form = read(request)?;
    let id = backend.save_draft(&form.draft().0)?;
    let invoice = backend.issue(id)?;
    let number = backend.invoice(invoice)?.row.number.unwrap_or_default();
    Ok(fill(backend, Update::new(), Form::default())?
        .done(tr!("Rechnung {} ausgestellt", number))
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
    Ok(empty
        .done(t("Entwurf gelöscht"))
        .go(Go::to(Screen::Invoices)))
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

    #[test]
    fn the_rate_before_survives_the_draft_and_is_never_guessed() {
        let mut two = form("5", "1");
        two.lines.push(two.lines[0].clone());
        two.lines[1].taxed = "7".into();
        let back = Form::of(&without_vat(&two).draft().0);
        assert!(back.lines.iter().all(|l| l.rate == "0"));
        assert_eq!([&*back.lines[0].taxed, &*back.lines[1].taxed], ["19", "7"]);
        // A draft of an older version does not know it.
        let mut old = without_vat(&two).draft().0;
        old.lines[1].rate_before = None;
        assert_eq!(Form::of(&old).lines[1].taxed, "");
    }

    #[test]
    fn details_of_somebody_else_are_doubtful() {
        let customer = |name: &str, street: &str, email: &str| Customer {
            name: name.into(),
            street: street.into(),
            post_code: "10117".into(),
            city: "Berlin".into(),
            email: email.into(),
            ..Customer::default()
        };
        let hotel = customer("Hotel", "Parkallee 3", "");
        let cafe = customer("Café", "Hauptstraße 8", "cafe@example.org");
        let known = [cafe.clone(), hotel.clone()];
        let ask = |typed: &Customer| doubtful(typed, stored(typed, &known).unwrap(), &known);
        assert!(!ask(&hotel));
        // Its own new address for mail is no question, that of the café is.
        assert!(!ask(&customer("Hotel", "Parkallee 3", "neu@example.org")));
        assert!(ask(&customer("Hotel", "Parkallee 3", "cafe@example.org")));
        let mixed = customer(" hotel ", "Hauptstraße 8", "cafe@example.org");
        assert!(ask(&mixed));
        assert_eq!(as_last_time(&mixed, &hotel, &known), hotel);
        let moved = customer("Hotel", "Neue Straße 1", "neu@example.org");
        assert!(ask(&moved));
        assert_eq!(
            as_last_time(&moved, &hotel, &known).email,
            "neu@example.org"
        );
        // A new name over old details: said, as it may be the same customer.
        assert!(shares(&customer("Bistro", "Hauptstraße 8", ""), &cafe));
        assert!(!shares(&customer("Bistro", "Nebenstraße 1", ""), &cafe));
    }
}
