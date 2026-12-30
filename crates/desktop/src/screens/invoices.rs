//! Rechnungen: drafts, issued and received invoices, and taking files in.

use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::settings::{backup_name, make_backup};
use super::{Screen, date as shown_date, day, money};
use crate::backend::{
    Backend, Direction, Draft, Filter, Imported, ImportedFile, InvoiceId, InvoiceKind, InvoiceRow,
    Result, Status, Suggested,
};
use crate::lang::{said, t};
use crate::router::{Ask, CHANGE, Go, OPEN, Request, Route, Tone, Update};
use crate::tr;

/// The event that takes files in, also when they are dropped.
pub const IMPORT: &str = "importieren";

/// The event that takes back what was put aside.
pub(super) const TAKE_BACK: &str = "zurueckholen";

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, list),
    Route::asking(IMPORT, Ask::Files, import),
    Route::new("zeigen", show),
    Route::new("aussortieren", sort_out),
    Route::new("pruefen", review),
    Route::new(TAKE_BACK, take_back),
    Route::new("alle-durchsuchen", search_all),
    Route::new("suche-loeschen", clear_search),
    Route::asking("sichern", Ask::Save, back_up),
];

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let some = !backend.invoices(&Filter::default())?.is_empty() || !backend.drafts()?.is_empty();
    let state = if some { "liste" } else { "leer" };
    let today = Local::now().date_naive();
    let queue = backend.queue()?;
    let busy = queue.read < queue.total;
    let unsaved = backup_due(backend.last_backup()?, backend.unsaved_since()?, today);
    Ok(list(backend, request)?
        .set("/state", state)
        .set(
            "/reading",
            json!({
                "shown": busy || !queue.sort_out.is_empty() || !queue.review.is_empty(),
                "busy": busy,
                "text": match (busy, queue.total) {
                    (true, total) => tr!("{} von {} gelesen", queue.read, total),
                    (false, 1) => t("1 Datei gelesen").into(),
                    (false, total) => tr!("{} Dateien gelesen", total),
                },
                "percent": 100 * queue.read / queue.total.max(1),
                "sort_out": queue.sort_out.len(),
                "review": queue.review.len(),
            }),
        )
        .set("/unsaved", unsaved.is_some())
        .set("/last_backup", unsaved.unwrap_or_default())
        .set("/backup_name", backup_name(today)))
}

/// So many days an invoice may be in no backup before it is worth a word.
const UNSAVED_DAYS: i64 = 14;

/// When invoices are in no backup for too long: when the last one was made,
/// empty if there is none.
fn backup_due(
    last: Option<DateTime<Utc>>,
    unsaved_since: Option<DateTime<Utc>>,
    today: NaiveDate,
) -> Option<String> {
    let day = |at: DateTime<Utc>| at.with_timezone(&Local).date_naive();
    unsaved_since.filter(|at| (today - day(*at)).num_days() >= UNSAVED_DAYS)?;
    Some(last.map_or_else(String::new, |at| {
        tr!("Letzte Sicherung am {}", shown_date(day(at)))
    }))
}

fn back_up(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(make_backup(backend, request)?.set("/unsaved", false))
}

/// The searched text again, in every invoice.
fn search_all(backend: &dyn Backend, request: &Request) -> Result<Update> {
    search_again(backend, request, "shown", "alle")
}

/// Everything the chosen filter has.
fn clear_search(backend: &dyn Backend, request: &Request) -> Result<Update> {
    search_again(backend, request, "search", "")
}

/// The list with one field changed; the search field has the keys again.
fn search_again(
    backend: &dyn Backend,
    request: &Request,
    field: &'static str,
    value: &str,
) -> Result<Update> {
    let mut request = request.clone();
    request.data[field] = value.into();
    Ok(list(backend, &request)?
        .set(format!("/{field}"), value)
        .focus("search.field"))
}

/// The rows as the filter and the search field say.
fn list(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let text = request.at("/search").as_str().unwrap_or("").trim();
    let shown = request.at("/shown").as_str().unwrap_or("");
    let direction = match shown {
        "erhalten" => Some(Direction::Incoming),
        "gestellt" => Some(Direction::Outgoing),
        _ => None,
    };
    let waiting = shown == "klaeren";
    let unpaid = shown == "offen";
    let mut rows: Vec<Value> = Vec::new();
    if direction != Some(Direction::Incoming) && !waiting && !unpaid {
        let wanted = text.to_lowercase();
        let drafts = backend.drafts()?;
        let found = drafts
            .iter()
            .filter(|d| d.customer.name.to_lowercase().contains(&wanted));
        for draft in found {
            rows.push(draft_row(backend, draft)?);
        }
    }
    let filter = Filter {
        direction,
        status: waiting.then_some(Status::Review),
        open: unpaid,
        text: Some(text.into()).filter(|t: &String| !t.is_empty()),
        ..Filter::default()
    };
    let today = Local::now().date_naive();
    let found = backend.invoices(&filter)?;
    let nothing = found.is_empty() && rows.is_empty();
    let mut update = Update::new();
    if unpaid {
        update = update
            .set("/to_pay", owed(&found, Direction::Incoming, today))
            .set("/to_get", owed(&found, Direction::Outgoing, today));
    } else {
        rows.extend(found.iter().map(|r| row(r, r.gross, today)));
    }
    // Put aside is out of the way, but a search still finds it.
    if filter.text.is_some() && !waiting && !unpaid {
        let aside = Filter {
            status: Some(Status::SetAside),
            ..filter
        };
        let aside = backend.invoices(&aside)?;
        rows.extend(aside.iter().map(|r| row(r, r.gross, today)));
    }
    let review = backend.invoices(&Filter {
        status: Some(Status::Review),
        ..Filter::default()
    })?;
    let view = match (nothing && rows.is_empty(), unpaid) {
        (true, _) => "nichts",
        (false, true) => "offen",
        (false, false) => "liste",
    };
    let (title, hint) = nothing_found(shown, text);
    Ok(update
        .set("/view", view)
        .set("/nothing", title)
        .set("/nothing_hint", hint)
        .set("/searched", !text.is_empty())
        .set("/filtered", !text.is_empty() && shown != "alle")
        .set("/rows", rows)
        .set("/waiting", review.len()))
}

/// What an empty list says, and where else to look.
fn nothing_found(shown: &str, text: &str) -> (String, &'static str) {
    if text.is_empty() {
        let title = match shown {
            "erhalten" => t("Noch keine erhaltenen Rechnungen"),
            "gestellt" => t("Noch keine gestellten Rechnungen"),
            "offen" => t("Keine offenen Rechnungen"),
            "klaeren" => t("Nichts zu klären"),
            _ => t("Keine Rechnungen"),
        };
        return (title.into(), "");
    }
    match shown {
        "erhalten" => (
            tr!("Keine erhaltenen Rechnungen für „{}“", text),
            t("Suchen Sie auch in gestellten Rechnungen und Entwürfen."),
        ),
        "gestellt" => (
            tr!("Keine gestellten Rechnungen für „{}“", text),
            t("Suchen Sie auch in erhaltenen Rechnungen."),
        ),
        "offen" => (
            tr!("Keine offenen Rechnungen für „{}“", text),
            t("Suchen Sie auch in bezahlten Rechnungen und Entwürfen."),
        ),
        "klaeren" => (
            tr!("Nichts zu klären für „{}“", text),
            t("Suchen Sie auch in den übrigen Rechnungen."),
        ),
        _ => (
            tr!("Keine Rechnungen für „{}“", text),
            t("Gesucht wird in Namen, Nummern und Dateinamen."),
        ),
    }
}

/// One side's open invoices, the first due on top, and their sum. What is
/// still to pay counts, so the rows add up to it.
fn owed(open: &[InvoiceRow], direction: Direction, today: NaiveDate) -> Value {
    let mut rows: Vec<&InvoiceRow> = open.iter().filter(|r| r.direction == direction).collect();
    rows.sort_by_key(|r| (r.due_date.is_none(), r.due_date));
    let mut sums: BTreeMap<&str, Decimal> = BTreeMap::new();
    for r in &rows {
        let currency = r.currency.as_deref().unwrap_or("EUR");
        *sums.entry(currency).or_default() += r.rest.unwrap_or_default();
    }
    let sums: Vec<String> = sums.iter().map(|(c, sum)| money(*sum, c)).collect();
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut row = row(r, r.rest, today);
            row["due"] = r
                .due_date
                .map_or_else(String::new, |d| tr!("Fällig am {}", shown_date(d)))
                .into();
            row
        })
        .collect();
    json!({"sum": sums.join(" + "), "rows": rows})
}

fn draft_row(backend: &dyn Backend, draft: &Draft) -> Result<Value> {
    let name = draft.customer.name.trim();
    let gross = backend.preview(draft)?.gross;
    Ok(json!({
        "id": format!("{DRAFT}{}", draft.id),
        "icon": "arrow-up-right",
        "party": if name.is_empty() { t("Ohne Kunden") } else { name },
        "number": "",
        "date": day(draft.date),
        "due": Value::Null,
        "total": money(gross, "EUR"),
        "state": t("Entwurf"),
        "variant": "ghost",
    }))
}

const DRAFT: &str = "entwurf:";

/// A plain PDF that waits: what the reader found, to be confirmed.
fn suggested_row(invoice: &InvoiceRow, s: &Suggested) -> Value {
    let supplier = s.supplier.as_deref();
    json!({
        "id": format!("{SUGGESTED}{}", invoice.id),
        "icon": "arrow-down-left",
        "party": supplier.or(invoice.file_name.as_deref()).unwrap_or(t("Ohne Namen")),
        "number": s.number,
        "date": day(s.date),
        "due": day(s.due_date),
        "total": s.gross.map(|g| match s.kind {
            InvoiceKind::Invoice => money(g, "EUR"),
            InvoiceKind::CreditNote => money(-g, "EUR"),
        }),
        "state": if s.hard_to_read { t("Kaum lesbar") } else { t("Vorschlag") },
        "variant": "secondary",
    })
}

const SUGGESTED: &str = "vorschlag:";

fn row(invoice: &InvoiceRow, amount: Option<Decimal>, today: NaiveDate) -> Value {
    if invoice.status == Status::Review
        && let Some(suggested) = &invoice.suggested
    {
        return suggested_row(invoice, suggested);
    }
    // Only what is out of the ordinary is worth a word, and only what is
    // still to be done is worth a colour (`outline`, orange in theme.json).
    let (state, variant) = if invoice.cancelled_by.is_some() {
        (t("Storniert"), "ghost")
    } else if invoice.cancels.is_some() {
        (t("Storno"), "ghost")
    } else if invoice.status == Status::SetAside {
        (t("Beiseitegelegt"), "ghost")
    } else if invoice.duplicate_of.is_some() {
        // Booked all the same: settled.
        let open = invoice.status == Status::Review;
        (t("Doppelt"), if open { "outline" } else { "ghost" })
    } else if invoice.overdue(today) {
        // Before "Zu klären", which has a list of its own.
        (t("Überfällig"), "outline")
    } else if invoice.status == Status::Review {
        (t("Zu klären"), "outline")
    } else if invoice.partly_paid() {
        (t("Teilweise bezahlt"), "outline")
    } else if !invoice.e_invoice {
        (t("Keine E-Rechnung"), "ghost")
    } else if invoice.kind == InvoiceKind::CreditNote {
        (t("Gutschrift"), "ghost")
    } else {
        ("", "ghost")
    };
    let currency = invoice.currency.as_deref().unwrap_or("EUR");
    json!({
        "id": invoice.id,
        "icon": match invoice.direction {
            Direction::Incoming => "arrow-down-left",
            Direction::Outgoing => "arrow-up-right",
        },
        "party": name(invoice),
        "number": invoice.number,
        "date": day(invoice.date.or(Some(invoice.received_at.date_naive()))),
        "due": day(invoice.due_date),
        "total": amount.map(|g| match invoice.kind {
            InvoiceKind::Invoice => money(g, currency),
            InvoiceKind::CreditNote => money(-g, currency),
        }),
        "state": state,
        "variant": variant,
    })
}

/// The other side, or at least the file.
pub(super) fn name(invoice: &InvoiceRow) -> &str {
    let name = invoice.partner.as_deref().or(invoice.file_name.as_deref());
    name.unwrap_or(t("Ohne Namen"))
}

fn show(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = request.text("id");
    if let Some(id) = id.strip_prefix(SUGGESTED) {
        return Ok(Update::new().go(super::review::at(id, Screen::Invoices)));
    }
    Ok(Update::new().go(match id.strip_prefix(DRAFT) {
        Some(draft) => Go::to(Screen::NewInvoice).with("/wanted", draft),
        None => super::invoice::at(id, Screen::Invoices),
    }))
}

fn sort_out(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().go(Go::to(Screen::SortOut)))
}

/// All that wait, one after the other.
fn review(_: &dyn Backend, _: &Request) -> Result<Update> {
    Ok(Update::new().go(super::review::at("", Screen::Invoices)))
}

fn take_back(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let ids: Vec<InvoiceId> = request.value("ids")?;
    backend.take_back(&ids)?;
    open(backend, request)
}

fn import(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let files = backend.import(&request.paths)?;
    let (tone, title, detail) = summary(&files);
    Ok(open(backend, request)?.say(tone, title, detail))
}

/// `3 neu, 1 schon vorhanden, 1 konnte nicht gelesen werden`, and why.
fn summary(files: &[ImportedFile]) -> (Tone, String, String) {
    let count = |f: fn(&Imported) -> bool| files.iter().filter(|x| f(&x.result)).count();
    let new = count(|r| matches!(r, Imported::EInvoice { .. } | Imported::NotEInvoice { .. }));
    let plain = count(|r| matches!(r, Imported::NotEInvoice { .. }));
    let known = count(|r| matches!(r, Imported::AlreadyThere { .. }));
    let failed = count(|r| matches!(r, Imported::Unreadable { .. }));
    let mut parts = Vec::new();
    if new > 0 {
        parts.push(match plain {
            0 => tr!("{} neu", new),
            p if p == new => tr!("{} neu, keine E-Rechnung", new),
            p => tr!("{} neu ({} davon keine E-Rechnung)", new, p),
        });
    }
    if known > 0 {
        parts.push(tr!("{} schon vorhanden", known));
    }
    match failed {
        0 => {}
        1 => parts.push(t("1 konnte nicht gelesen werden").into()),
        n => parts.push(tr!("{} konnten nicht gelesen werden", n)),
    }
    let reasons: Vec<String> = files
        .iter()
        .filter_map(|f| match &f.result {
            Imported::Unreadable { reason } => Some(format!("{}: {}", f.name, said(reason))),
            _ => None,
        })
        .collect();
    const MOST: usize = 4;
    let mut detail = reasons[..reasons.len().min(MOST)].join("\n");
    if reasons.len() > MOST {
        detail.push_str(&tr!("\nund {} weitere", reasons.len() - MOST));
    }
    let tone = match (failed, new + known) {
        (0, _) => Tone::Done,
        (_, 0) => Tone::Error,
        _ => Tone::Warning,
    };
    (tone, parts.join(", "), detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_is_summed_up_in_one_line() {
        let id = InvoiceId::new();
        let file = |result| ImportedFile {
            name: "a.pdf".into(),
            result,
        };
        let new = || file(Imported::EInvoice { id });
        let plain = || {
            file(Imported::NotEInvoice {
                id,
                reason: String::new(),
            })
        };
        let known = || file(Imported::AlreadyThere { id });
        let bad = || {
            file(Imported::Unreadable {
                reason: "Kaputt.".into(),
            })
        };
        let says = |files: &[ImportedFile]| {
            let (tone, title, _) = summary(files);
            (tone, title)
        };
        assert_eq!(
            says(&[new(), new(), plain(), known(), bad()]),
            (
                Tone::Warning,
                "3 neu (1 davon keine E-Rechnung), 1 schon vorhanden, 1 konnte nicht gelesen werden"
                    .into()
            )
        );
        assert_eq!(says(&[new()]), (Tone::Done, "1 neu".into()));
        assert_eq!(
            says(&[bad(), bad()]),
            (Tone::Error, "2 konnten nicht gelesen werden".into())
        );
        let many: Vec<_> = (0..6).map(|_| bad()).collect();
        assert!(summary(&many).2.ends_with("und 2 weitere"));
    }

    #[test]
    fn the_backup_is_worth_a_word_after_two_weeks() {
        let at = |day: &str| format!("{day}T12:00:00Z").parse::<DateTime<Utc>>().ok();
        let today = "2027-01-20".parse().unwrap();
        let says = |last, since| backup_due(last, since, today);
        assert_eq!(says(None, None), None);
        assert_eq!(says(at("2026-01-01"), None), None);
        assert_eq!(says(None, at("2027-01-07")), None);
        // Before the first one there is no date to name.
        assert_eq!(says(None, at("2027-01-06")).as_deref(), Some(""));
        assert_eq!(
            says(at("2026-12-03"), at("2026-12-04")).as_deref(),
            Some("Letzte Sicherung am 03.12.2026")
        );
    }

    #[test]
    fn what_is_owed_is_summed_by_side_and_currency() {
        let row = |direction, currency: &str, amount: i64, due: &str| InvoiceRow {
            id: InvoiceId::new(),
            direction,
            kind: InvoiceKind::Invoice,
            number: None,
            date: None,
            due_date: due.parse().ok(),
            partner: None,
            net: None,
            vat: None,
            // Part of it is paid: what is left counts.
            gross: Some(Decimal::new(amount, 2)),
            amount_due: Some(Decimal::new(amount, 2)),
            rest: Some(Decimal::new(amount, 2)),
            currency: Some(currency.into()),
            e_invoice: true,
            format: None,
            status: Status::Booked,
            cancelled_by: None,
            cancels: None,
            duplicate_of: None,
            paid: None,
            open: true,
            file_name: None,
            suggested: None,
            received_at: Default::default(),
        };
        let (from_us, to_us) = (Direction::Outgoing, Direction::Incoming);
        let today = "2026-12-10".parse().unwrap();
        // Half of it came over the bank account.
        let half = InvoiceRow {
            amount_due: Some(Decimal::new(2100, 2)),
            ..row(to_us, "EUR", 1050, "")
        };
        let open = [
            half,
            row(to_us, "EUR", 50, "2026-12-12"),
            row(from_us, "USD", 700, "2026-12-01"),
            row(to_us, "EUR", 200, "2026-12-07"),
            row(from_us, "EUR", 100, "2026-12-30"),
        ];
        let pay = owed(&open, to_us, today);
        assert_eq!(pay["sum"], "13,00\u{a0}€");
        let dues = |side: &Value| -> Vec<(String, String, String)> {
            let text = |v: &Value| v.as_str().unwrap().to_string();
            let rows = side["rows"].as_array().unwrap();
            rows.iter()
                .map(|r| (text(&r["due"]), text(&r["total"]), text(&r["state"])))
                .collect()
        };
        let said = |due: &str, total: &str, state: &str| {
            let total = total.replace(' ', "\u{a0}");
            (due.to_string(), total, state.to_string())
        };
        // The first due on top, without a date at the end.
        assert_eq!(
            dues(&pay),
            [
                said("Fällig am 07.12.2026", "2,00 €", "Überfällig"),
                said("Fällig am 12.12.2026", "0,50 €", ""),
                said("", "10,50 €", "Teilweise bezahlt"),
            ]
        );
        // Currencies are never added up.
        let get = owed(&open, from_us, today);
        assert_eq!(get["sum"], "1,00\u{a0}€ + 7,00\u{a0}$");
        assert_eq!(dues(&get).len(), 2);
        assert_eq!(owed(&[], to_us, today), json!({"sum": "", "rows": []}));
    }

    #[test]
    fn an_empty_list_says_what_was_looked_for() {
        assert_eq!(
            nothing_found("offen", "Café").0,
            "Keine offenen Rechnungen für „Café“"
        );
        assert_eq!(nothing_found("offen", "").0, "Keine offenen Rechnungen");
        assert_eq!(nothing_found("alle", "x").0, "Keine Rechnungen für „x“");
    }
}
