//! Buchhaltung: what needs an answer first, then what is booked, then the
//! month's hand-over to the tax adviser.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};

use super::{Screen, date, day, money, percent};
use crate::backend::{
    Backend, Booking, BookingLine, Details, FieldProblem, InvoiceId, InvoiceRow, Month, Period,
    PostingRow, Result, Side, Status, UserError,
};
use crate::format::{GermanFormatter, parse_amount};
use crate::router::{Ask, CHANGE, Go, OPEN, Request, Route, Tone, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, find_accounts),
    Route::new("monat", choose),
    Route::new("klaeren", ask),
    Route::new("angaben", enter_details),
    Route::new("buchen", book),
    Route::new("ablegen", set_aside),
    Route::new("ansehen", look),
    Route::new("export-pruefen", check_export),
    Route::asking("exportieren", Ask::Folder, export),
];

/// Shows the month that was open before, else the newest; an invoice asked
/// for elsewhere opens right away.
fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let wanted = request.at("/wanted").as_str().unwrap_or("").to_string();
    let wanted: Option<InvoiceId> = wanted.parse().ok();
    let months = backend.months()?;
    let of_wanted = match wanted {
        Some(id) => Some(month_of(&backend.invoice(id)?.row)),
        None => None,
    };
    let before = request.at("/month").as_str().and_then(parse_month);
    let Some(month) = of_wanted
        .or(before)
        .and_then(|p| months.iter().find(|m| m.month == p))
        .or(months.first())
    else {
        return Ok(Update::new().set("/state", "leer"));
    };
    let options: Vec<Value> = months
        .iter()
        .map(|m| json!({"value": id(m.month), "label": name(m.month)}))
        .collect();
    let mut update = show(backend, month)?
        .set("/months", options)
        .set("/month", id(month.month))
        .set("/wanted", "")
        .set("/returning", wanted.is_some())
        .set("/state", "liste");
    if let Some(wanted) = wanted {
        update.data.extend(question(backend, wanted)?.data);
    }
    Ok(update)
}

fn month_of(row: &InvoiceRow) -> Period {
    Period::of(row.date.unwrap_or_else(|| row.received_at.date_naive()))
}

fn choose(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let wanted = current(request)?;
    match backend.months()?.iter().find(|m| m.month == wanted) {
        Some(month) => show(backend, month),
        None => open(backend, request),
    }
}

fn current(request: &Request) -> Result<Period> {
    let month = request.at("/month").as_str().and_then(parse_month);
    month.ok_or_else(|| UserError::new("Bitte wählen Sie zuerst einen Monat aus."))
}

/// `2027-01`
fn id(month: Period) -> String {
    month.first_day().format("%Y-%m").to_string()
}

fn parse_month(id: &str) -> Option<Period> {
    format!("{id}-01").parse().ok().map(Period::of)
}

/// `Januar 2027`
fn name(month: Period) -> String {
    let options = eui_core::format::DateOptions {
        format: Some("MMMM yyyy".into()),
        ..Default::default()
    };
    let first = Value::from(month.first_day().to_string());
    eui_core::format::format_date_value(&GermanFormatter, &first, &options)
}

fn show(backend: &dyn Backend, month: &Month) -> Result<Update> {
    let mut open = Vec::new();
    // Nothing waits for a month that is closed.
    for row in month.open.iter().filter(|_| month.locked_at.is_none()) {
        open.push(waiting(backend, row)?);
    }
    let rows: Vec<Value> = backend.postings(month.month)?.iter().map(posting).collect();
    let closed = month
        .locked_at
        .map(|at| format!("Abgeschlossen am {}", date(at.date())));
    let nothing = rows.is_empty() && open.is_empty();
    Ok(Update::new()
        .set("/month_name", name(month.month))
        .set("/open", open)
        .set("/rows", rows)
        .set("/booked", !month.postings.eq(&0))
        .set("/nothing", nothing)
        .set("/closed", closed.unwrap_or_default()))
}

/// The supplier is already named above the reason in all three views.
pub(super) fn review_text<'a>(party: &str, reason: &'a str) -> &'a str {
    match reason.strip_prefix(party) {
        Some(" ist ein neuer Lieferant. Bitte bestätigen, auf welches Konto gebucht wird.") => {
            "Neuer Lieferant. Bitte prüfen Sie das Buchungskonto."
        }
        _ => reason,
    }
}

fn waiting(backend: &dyn Backend, row: &InvoiceRow) -> Result<Value> {
    let reasons = backend.invoice(row.id)?.reasons;
    let reason = reasons.first().map(|r| r.text.clone()).unwrap_or_default();
    let party = super::invoices::name(row);
    let reason = review_text(party, &reason);
    Ok(json!({
        "id": row.id,
        "party": party,
        "reason": reason,
        "total": row.gross.map(|g| money(g, row.currency.as_deref().unwrap_or("EUR"))),
    }))
}

fn posting(p: &PostingRow) -> Value {
    let state = match (p.reversal, p.reversed) {
        (true, _) => "Rückbuchung",
        (_, true) => "Zurückgenommen",
        _ => "",
    };
    // Accounts from 70000 are suppliers, theirs grow in Haben; a customer's
    // in Soll. The other way round is a credit or a reversal.
    let usual = if p.account >= 70_000 {
        Side::Haben
    } else {
        Side::Soll
    };
    let amount = if p.side == usual { p.amount } else { -p.amount };
    json!({
        "id": p.id,
        "document": p.document,
        "date": day(Some(p.date)),
        "party": p.account_name,
        "number": p.document_number,
        "account": format!("{} {}", p.contra_account, p.contra_name),
        "total": money(amount, "EUR"),
        "state": state,
    })
}

// ---- one invoice's booking ------------------------------------------------

/// The booking of an invoice as the dialog edits it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Form {
    lines: Vec<Line>,
    remember: bool,
    details: Entered,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Line {
    /// The account's number, as its option's value.
    account: String,
    /// The last real account there.
    chosen: String,
    /// `1.273,82 € mit 19 %`, when there are several.
    label: String,
    rate: String,
    gross: String,
}

/// What a plain PDF says, typed in by the person.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entered {
    number: String,
    date: Option<String>,
    partner: String,
    net: String,
    vat: String,
}

fn ask(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(question(backend, request.value("id")?)?.set("/returning", false))
}

fn question(backend: &dyn Backend, id: InvoiceId) -> Result<Update> {
    let detail = backend.invoice(id)?;
    let row = &detail.row;
    let proposal = backend.proposal(id)?;
    let currency = row.currency.as_deref().unwrap_or("EUR");
    let booked = matches!(row.status, Status::Booked | Status::Locked);
    let copy = row.duplicate_of.is_some();
    let incomplete = detail.content.is_none() && row.gross.is_none();
    let several = proposal.lines.len() > 1;
    let mut lines: Vec<Line> = proposal
        .lines
        .iter()
        .map(|l| Line {
            account: l.account.to_string(),
            chosen: l.account.to_string(),
            label: if several {
                format!("{} mit {}", money(l.gross, "EUR"), percent(l.vat_rate))
            } else {
                String::new()
            },
            rate: l.vat_rate.to_string(),
            gross: l.gross.to_string(),
        })
        .collect();
    // Nothing proposed: the person chooses the account and the rate.
    let free = lines.is_empty() && !incomplete;
    if free {
        lines.push(Line {
            rate: "19".into(),
            gross: row.gross.unwrap_or_default().to_string(),
            ..Line::default()
        });
    }
    let accounts: Vec<Value> = backend
        .accounts(row.direction)?
        .iter()
        .map(
            |a| json!({"value": a.number.to_string(), "label": format!("{} {}", a.number, a.name)}),
        )
        .collect();
    let reasons: Vec<Value> = proposal
        .reasons
        .iter()
        .map(|r| json!({"text": review_text(super::invoices::name(row), &r.text)}))
        .collect();
    let form = Form {
        lines,
        remember: !booked,
        details: Entered {
            number: row.number.clone().unwrap_or_default(),
            date: row.date.map(|d| d.to_string()),
            partner: row.partner.clone().unwrap_or_default(),
            ..Entered::default()
        },
    };
    let mut line = vec![];
    line.extend(row.number.clone());
    line.extend(row.date.map(date));
    line.extend(row.gross.map(|g| money(g, currency)));
    Ok(Update::new()
        .set("/accounts", accounts)
        .set("/form", to_value(form).expect("plain values"))
        .set("/refused", "")
        .set("/problems", json!({}))
        .set(
            "/asked",
            json!({
                "id": id,
                "party": super::invoices::name(row),
                "line": line.join(" · "),
                "reasons": reasons,
                "incomplete": incomplete,
                "free": free,
                "booked": booked,
                "copy": copy,
                "prefer_skip": copy && row.status != Status::SetAside,
                "aside": row.status == Status::SetAside,
                "date": proposal.date.to_string(),
            }),
        )
        .set("/asking", true))
}

/// Enter in the account search leaves the searched text as the value: it
/// means the first account found, or none and everything stays.
fn find_accounts(_: &dyn Backend, request: &Request) -> Result<Update> {
    let accounts: Vec<(&str, String)> = request
        .at("/accounts")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["value"].as_str()?, a["label"].as_str()?.to_lowercase())))
        .collect();
    let form: Form = request.form()?;
    let mut update = Update::new();
    for (i, line) in form.lines.iter().enumerate() {
        let typed = line.account.trim().to_lowercase();
        if typed.is_empty() || typed == line.chosen {
            continue;
        }
        let exact = accounts.iter().find(|(number, _)| *number == typed);
        let found = exact.or_else(|| accounts.iter().find(|(_, label)| label.contains(&typed)));
        let number = found.map_or(line.chosen.as_str(), |(number, _)| number);
        update = update
            .set(format!("/form/lines/{i}/account"), number)
            .set(format!("/form/lines/{i}/chosen"), number);
    }
    Ok(update)
}

fn asked(request: &Request) -> Result<InvoiceId> {
    let id = request.at("/asked/id").as_str().unwrap_or("");
    id.parse()
        .map_err(|_| UserError::new("Die Rechnung wurde nicht gefunden."))
}

/// The amounts of a plain PDF; then the booking can be proposed.
fn enter_details(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = asked(request)?;
    let entered = request.form::<Form>()?.details;
    let mut wrong = Vec::new();
    let mut problem = |field: &str, message: &str| {
        wrong.push(FieldProblem {
            field: format!("details.{field}"),
            message: message.into(),
        });
    };
    for (field, text, message) in [
        ("partner", &entered.partner, "Der Name fehlt."),
        ("number", &entered.number, "Die Rechnungsnummer fehlt."),
    ] {
        if text.trim().is_empty() {
            problem(field, message);
        }
    }
    let date = entered.date.as_deref().and_then(|d| d.parse().ok());
    if date.is_none() {
        problem("date", "Das Rechnungsdatum fehlt.");
    }
    let net = parse_amount(&entered.net);
    if net.is_none() {
        problem("net", "Bitte den Betrag ohne Umsatzsteuer angeben.");
    }
    let vat = if entered.vat.trim().is_empty() {
        Some(Decimal::ZERO)
    } else {
        parse_amount(&entered.vat)
    };
    if vat.is_none() {
        problem("vat", "Das ist kein Betrag.");
    }
    let (Some(date), Some(net), Some(vat), true) = (date, net, vat, wrong.is_empty()) else {
        return Ok(Update::new().set("/problems", crate::router::problems(&wrong)));
    };
    let details = Details {
        number: entered.number,
        date,
        due_date: None,
        partner: entered.partner,
        net,
        vat,
    };
    backend.set_details(id, &details).map_err(|mut e| {
        for p in &mut e.fields {
            p.field = format!("details.{}", p.field);
        }
        e
    })?;
    question(backend, id)
}

fn book(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = asked(request)?;
    let form: Form = request.form()?;
    let mut lines = Vec::new();
    for (i, l) in form.lines.iter().enumerate() {
        let Ok(account) = l.account.parse() else {
            let missing = json!({"account": "Bitte ein Konto wählen."});
            return Ok(Update::new().set(format!("/form/lines/{i}/problems"), missing));
        };
        lines.push(BookingLine {
            account,
            vat_rate: l.rate.parse().unwrap_or_default(),
            gross: l.gross.parse().unwrap_or_default(),
        });
    }
    let booking = Booking {
        date: request
            .at("/asked/date")
            .as_str()
            .and_then(|d| d.parse().ok()),
        lines,
        remember: form.remember,
    };
    // Said in the dialog, where the person is looking.
    let more = match backend.book(id, &booking) {
        Ok(more) => more,
        Err(e) => {
            let texts: Vec<String> = match e.fields.as_slice() {
                [] => vec![e.title, e.detail],
                fields => fields.iter().map(|f| f.message.clone()).collect(),
            };
            return Ok(Update::new().set("/refused", texts.join("\n").trim()));
        }
    };
    let said = match more {
        0 => "Gebucht".into(),
        n => format!("{} Rechnungen dieses Lieferanten gebucht", n + 1),
    };
    // The month of the booking date may be another one now.
    let update = reload(backend, request)?.done(said);
    Ok(if request.at("/returning") == true {
        update.go(super::invoice::at(&id.to_string(), Screen::Invoices))
    } else {
        update
    })
}

fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.set_aside(asked(request)?)?;
    let update = reload(backend, request)?.done("Beiseitegelegt, wird nicht gebucht");
    Ok(if request.at("/returning") == true {
        update.go(Go::to(Screen::Invoices))
    } else {
        update
    })
}

fn reload(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let mut request = request.clone();
    if let Some(data) = request.data.as_object_mut() {
        data.insert("wanted".into(), "".into());
    }
    Ok(open(backend, &request)?
        .set("/asking", false)
        .set("/refused", ""))
}

fn look(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = asked(request)?.to_string();
    Ok(Update::new()
        .set("/asking", false)
        .go(super::invoice::at(&id, Screen::Bookkeeping)))
}

// ---- the hand-over ----------------------------------------------------------

/// Says what is in the way before anything happens, else asks.
fn check_export(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let month = current(request)?;
    let blockers = backend.export_blockers(month)?;
    if blockers.is_empty() {
        return Ok(Update::new().set("/exporting", true));
    }
    let title = format!("{} lässt sich noch nicht exportieren.", name(month));
    let settings = backend.settings()?.datev;
    let update = Update::new().say(Tone::Warning, title, blockers.join("\n"));
    // The one thing that is fixed elsewhere: go there.
    if blockers.len() == 1 && (settings.consultant.is_none() || settings.client.is_none()) {
        return Ok(update.go(Go::to(Screen::Settings).with("/tab", "steuerberatung")));
    }
    Ok(update)
}

fn export(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(folder) = request.paths.first() else {
        return Err(UserError::new("Es wurde kein Ordner ausgewählt."));
    };
    let month = current(request)?;
    let record = backend.export_datev(month, folder)?;
    let title = format!(
        "{} exportiert: {} Dateien in {}",
        name(month),
        record.files.len(),
        folder.display()
    );
    let tone = if record.warnings.is_empty() {
        Tone::Done
    } else {
        Tone::Warning
    };
    let update = reload(backend, request)?.set("/exporting", false);
    Ok(update.say(tone, title, record.warnings.join("\n")))
}
