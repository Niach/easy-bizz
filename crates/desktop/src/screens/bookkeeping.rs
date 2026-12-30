//! Buchhaltung: what needs an answer first, then what is booked, then the
//! month's hand-over to the tax adviser.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json, to_value};

use super::{Screen, closing, date, day, money, percent, till};
use crate::backend::{
    Backend, Booking, BookingLine, InvoiceId, InvoiceRow, Month, Period, PostingRow, Result, Side,
    Status, UserError,
};
use crate::format::GermanFormatter;
use crate::lang::{said, t};
use crate::router::{Action, Ask, CHANGE, Go, OPEN, Request, Route, Tone, Update};
use crate::tr;

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, find_accounts),
    Route::new("monat", choose),
    Route::new("klaeren", ask),
    Route::new("buchen", book),
    Route::new("ablegen", set_aside),
    Route::new("ansehen", look),
    Route::new("kasse-tage", toggle_days),
    Route::new("kasse-offen", show_waiting),
    Route::new("kasse-filter", filter_days),
    Route::new("abschluss", look_at_closing),
    Route::new("export-pruefen", check_export),
    Route::asking("ordner", Ask::Folder, choose_folder),
    Route::new("exportieren", export),
    Route::asking("erneut-exportieren", Ask::Folder, export_again),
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
    let mut update = show(backend, month, request)?
        .set("/months", options)
        .set("/month", id(month.month))
        .set("/wanted", "")
        .set(
            "/returning",
            wanted.is_some() && request.at("/stay") != true,
        )
        .set("/stay", false)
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
        Some(month) => show(backend, month, request),
        None => open(backend, request),
    }
}

fn current(request: &Request) -> Result<Period> {
    let month = request.at("/month").as_str().and_then(parse_month);
    month.ok_or_else(|| UserError::new("Bitte wählen Sie zuerst einen Monat aus."))
}

/// `2027-01`
pub(super) fn id(month: Period) -> String {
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

fn show(backend: &dyn Backend, month: &Month, request: &Request) -> Result<Update> {
    let mut open = Vec::new();
    // Nothing waits for a month that is closed.
    for row in month.open.iter().filter(|_| month.locked_at.is_none()) {
        open.push(waiting(backend, row)?);
    }
    let part = till::of_month(backend, month.month)?;
    // A closing's entries are behind its own row.
    let of_till = |p: &&PostingRow| part.closings.iter().any(|c| c.id == p.document);
    let postings = backend.postings(month.month)?;
    let rows: Vec<Value> = postings
        .iter()
        .filter(|p| !of_till(p))
        .map(posting)
        .collect();
    let closed = month
        .locked_at
        .map(|at| tr!("Abgeschlossen am {}", date(at.date())));
    let nothing = rows.is_empty() && open.is_empty() && part.closings.is_empty();
    let days = request.at("/till_open") == true;
    let shown = request.at("/till_shown").as_str().unwrap_or("alle");
    let update = till::show_month(backend, &part, days, shown, Update::new())?;
    Ok(update
        .set("/month_name", name(month.month))
        .set("/open", open)
        .set("/rows", rows)
        .set("/booked", !month.postings.eq(&0))
        .set("/nothing", nothing)
        .set("/closed", closed.unwrap_or_default()))
}

/// The days of the till, open or not.
fn days(backend: &dyn Backend, request: &Request, open: bool, shown: &str) -> Result<Update> {
    let part = till::of_month(backend, current(request)?)?;
    till::show_month(backend, &part, open, shown, Update::new())
}

fn toggle_days(backend: &dyn Backend, request: &Request) -> Result<Update> {
    days(backend, request, request.at("/till_open") != true, "alle")
}

fn show_waiting(backend: &dyn Backend, request: &Request) -> Result<Update> {
    days(backend, request, true, "offen")
}

fn filter_days(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let shown = request.at("/till_shown").as_str().unwrap_or("alle");
    days(backend, request, true, shown)
}

fn look_at_closing(_: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(match request.text("id") {
        // A day without one.
        gap if gap.starts_with("gap-") => Update::new(),
        _ => Update::new().go(closing::at(request.value("id")?)),
    })
}

/// The supplier is already named above the reason in all three views.
pub(super) fn review_text(party: &str, reason: &str) -> String {
    match reason.strip_prefix(party) {
        Some(" ist ein neuer Lieferant. Bitte bestätigen, auf welches Konto gebucht wird.") => {
            t("Neuer Lieferant. Bitte prüfen Sie das Buchungskonto.").into()
        }
        _ => said(reason),
    }
}

fn waiting(backend: &dyn Backend, row: &InvoiceRow) -> Result<Value> {
    let reasons = backend.invoice(row.id)?.reasons;
    // Several bills of one supplier often say the same: the date and the
    // number tell them apart, or at least the file.
    let day = row.date.unwrap_or_else(|| row.received_at.date_naive());
    let party = super::invoices::name(row);
    let number = row.number.as_deref().filter(|n| !n.trim().is_empty());
    let known = number.or(row.file_name.as_deref().filter(|f| *f != party));
    let number = known.map(|n| middle(n, NUMBER_LENGTH));
    let mut line = vec![date(day)];
    line.extend(number.clone());
    line.extend(reasons.first().map(|r| said(&r.short)));
    Ok(json!({
        "id": row.id,
        "party": party,
        "line": line.join("  ·  "),
        "full": known.filter(|n| Some(*n) != number.as_deref()).unwrap_or(""),
        "total": row.gross.map(|g| money(g, row.currency.as_deref().unwrap_or("EUR"))),
    }))
}

/// So many characters of a number fit beside the date and the reason.
const NUMBER_LENGTH: usize = 26;

/// `2026/NIEDERLASS…KORREKTUR-2`: the end tells similar numbers apart.
fn middle(text: &str, most: usize) -> String {
    let letters: Vec<char> = text.chars().collect();
    if letters.len() <= most {
        return text.into();
    }
    let end = most / 2;
    let start = most - 1 - end;
    let part = |letters: &[char]| letters.iter().collect::<String>();
    format!(
        "{}…{}",
        part(&letters[..start]),
        part(&letters[letters.len() - end..])
    )
}

fn posting(p: &PostingRow) -> Value {
    let state = match (p.reversal, p.reversed) {
        (true, _) => t("Rückbuchung"),
        (_, true) => t("Zurückgenommen"),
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

fn ask(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id: InvoiceId = request.value("id")?;
    if backend.closing(id).is_ok() {
        return Ok(Update::new().go(closing::at(id)));
    }
    let detail = backend.invoice(id)?;
    // A plain PDF: first what it says, then its booking.
    if detail.content.is_none() && detail.row.gross.is_none() {
        return Ok(Update::new().go(super::review::at(&id.to_string(), Screen::Bookkeeping)));
    }
    Ok(question(backend, id)?.set("/returning", false))
}

fn question(backend: &dyn Backend, id: InvoiceId) -> Result<Update> {
    let detail = backend.invoice(id)?;
    let row = &detail.row;
    let proposal = backend.proposal(id)?;
    let currency = row.currency.as_deref().unwrap_or("EUR");
    let booked = matches!(row.status, Status::Booked | Status::Locked);
    let copy = row.duplicate_of.is_some();
    let several = proposal.lines.len() > 1;
    let mut lines: Vec<Line> = proposal
        .lines
        .iter()
        .map(|l| Line {
            account: l.account.to_string(),
            chosen: l.account.to_string(),
            label: if several {
                tr!("{} mit {}", money(l.gross, "EUR"), percent(l.vat_rate))
            } else {
                String::new()
            },
            rate: l.vat_rate.to_string(),
            gross: l.gross.to_string(),
        })
        .collect();
    // Nothing proposed: the person chooses the account and the rate.
    let free = lines.is_empty();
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

fn book(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = asked(request)?;
    let form: Form = request.form()?;
    let mut lines = Vec::new();
    for (i, l) in form.lines.iter().enumerate() {
        let Ok(account) = l.account.parse() else {
            let missing = json!({"account": t("Bitte ein Konto wählen.")});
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
                [] => vec![said(&e.title), said(&e.detail)],
                fields => fields.iter().map(|f| said(&f.message)).collect(),
            };
            return Ok(Update::new().set("/refused", texts.join("\n").trim()));
        }
    };
    let said = match more {
        0 => t("Gebucht").into(),
        n => tr!("{} Rechnungen dieses Lieferanten gebucht", n + 1),
    };
    // The month of the booking date may be another one now.
    let update = reload(backend, request)?.done(said);
    Ok(if request.at("/returning") == true {
        update.go(super::invoice::at(&id.to_string(), Screen::Invoices))
    } else {
        to_next(update, request, id)
    })
}

/// The next waiting invoice has the keys now: the one that followed `done`,
/// or the first.
fn to_next(update: Update, request: &Request, done: InvoiceId) -> Update {
    let ids = |rows: &Value| -> Vec<String> {
        let rows = rows.as_array().into_iter().flatten();
        rows.filter_map(|r| Some(r["id"].as_str()?.to_string()))
            .collect()
    };
    let before = ids(request.at("/open"));
    let Some(at) = before.iter().position(|id| *id == done.to_string()) else {
        return update;
    };
    let left = update.data.iter().rev().find(|(path, _)| path == "/open");
    let left = left.map(|(_, rows)| ids(rows)).unwrap_or_default();
    let next = before[at + 1..].iter().find(|id| left.contains(id));
    match next.or(left.first()) {
        Some(id) => {
            let button = format!("open_press.{id}");
            update.focus(button)
        }
        None => update,
    }
}

fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let id = asked(request)?;
    backend.set_aside(id)?;
    let update = reload(backend, request)?.done(t("Beiseitegelegt, wird nicht gebucht"));
    Ok(if request.at("/returning") == true {
        update.go(Go::to(Screen::Invoices))
    } else {
        to_next(update, request, id)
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

/// Says what is in the way before anything happens, else asks for the
/// folder.
fn check_export(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let month = current(request)?;
    let blockers = backend.export_blockers(month)?;
    if blockers.is_empty() {
        return Ok(Update::new().then("ordner"));
    }
    let title = tr!("{} lässt sich noch nicht exportieren.", name(month));
    let settings = backend.settings()?.datev;
    let update = Update::new().say(Tone::Warning, title, blockers.join("\n"));
    // The one thing that is fixed elsewhere: go there.
    if blockers.len() == 1 && (settings.consultant.is_none() || settings.client.is_none()) {
        return Ok(update.go(Go::to(Screen::Settings).with("/tab", "steuerberatung")));
    }
    let waiting = till::of_month(backend, month)?.waiting;
    if waiting > 0 && blockers.len() == 1 {
        return Ok(update.offer(Action {
            label: t("Prüfen"),
            screen: Screen::Bookkeeping,
            event: "kasse-offen",
            values: Map::new(),
        }));
    }
    Ok(update)
}

/// The folder is known: only now does it ask whether to close the month.
/// Until that is confirmed nothing is written and the month stays open.
fn choose_folder(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let folder = chosen_folder(request)?;
    let month = current(request)?;
    // The month could be changed while the system's dialog was open.
    if !backend.export_blockers(month)?.is_empty() {
        return check_export(backend, request);
    }
    let closed: Vec<Period> = backend
        .months()?
        .iter()
        .filter(|m| m.locked_at.is_some())
        .map(|m| m.month)
        .collect();
    let mut later = month.next();
    while closed.contains(&later) {
        later = later.next();
    }
    Ok(Update::new()
        .set(
            "/export",
            json!({
                "title": tr!("{} abschließen?", name(month)),
                "text": tr!("Spätere Änderungen werden im {} gebucht.", name(later)),
                "folder": folder.display().to_string(),
                "shown": shown_folder(folder, dirs::home_dir().as_deref()),
            }),
        )
        .set("/exporting", true))
}

fn chosen_folder(request: &Request) -> Result<&Path> {
    let folder = request.paths.first();
    folder
        .map(PathBuf::as_path)
        .ok_or_else(|| UserError::new("Es wurde kein Ordner ausgewählt."))
}

/// `Dokumente / Buchhaltung / Oktober 2026`, from the home folder on.
fn shown_folder(folder: &Path, home: Option<&Path>) -> String {
    let inside = home.and_then(|home| folder.strip_prefix(home).ok());
    match inside.filter(|p| p.components().next().is_some()) {
        Some(inside) => {
            let parts: Vec<_> = inside.iter().map(|p| p.to_string_lossy()).collect();
            parts.join(" / ")
        }
        None => folder.display().to_string(),
    }
}

/// Closes the month and writes its files where the dialog says.
fn export(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let folder = request.at("/export/folder").as_str().unwrap_or("");
    if folder.is_empty() {
        return Err(UserError::new("Es wurde kein Ordner ausgewählt."));
    }
    write_export(backend, request, Path::new(folder))
}

/// The files of a closed month once more.
fn export_again(backend: &dyn Backend, request: &Request) -> Result<Update> {
    write_export(backend, request, chosen_folder(request)?)
}

fn write_export(backend: &dyn Backend, request: &Request, folder: &Path) -> Result<Update> {
    let month = current(request)?;
    let record = backend.export_datev(month, folder)?;
    let title = tr!(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_reads_from_home_on() {
        let home = Path::new("/home/laden");
        let shown = |folder: &str| shown_folder(Path::new(folder), Some(home));
        assert_eq!(
            shown("/home/laden/Dokumente/Oktober 2026"),
            "Dokumente / Oktober 2026"
        );
        assert_eq!(shown("/home/laden"), "/home/laden");
        assert_eq!(shown("/media/stick"), "/media/stick");
    }

    #[test]
    fn a_long_number_keeps_both_ends() {
        assert_eq!(middle("S-060", 26), "S-060");
        let long = middle("2026/NIEDERLASSUNG-SÜD/ABTEILUNG-7/KORREKTUR-2", 26);
        assert_eq!(long, "2026/NIEDERL…7/KORREKTUR-2");
        assert_eq!(long.chars().count(), 26);
    }
}
