//! Rechnungen: drafts, issued and received invoices, and taking files in.

use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::settings::{backup_name, make_backup};
use super::{Screen, date as shown_date, day, money};
use crate::backend::{
    Backend, Direction, Draft, Filter, Imported, ImportedFile, InvoiceKind, InvoiceRow, Result,
    Status,
};
use crate::router::{Ask, CHANGE, Go, OPEN, Request, Route, Tone, Update};

/// The event that takes files in, also when they are dropped.
pub const IMPORT: &str = "importieren";

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new(CHANGE, list),
    Route::asking(IMPORT, Ask::Files, import),
    Route::new("zeigen", show),
    Route::asking("sichern", Ask::Save, back_up),
];

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let some = !backend.invoices(&Filter::default())?.is_empty() || !backend.drafts()?.is_empty();
    let state = if some { "liste" } else { "leer" };
    let today = Local::now().date_naive();
    let unsaved = backup_due(backend.last_backup()?, backend.unsaved_since()?, today);
    Ok(list(backend, request)?
        .set("/state", state)
        .set("/unsaved", unsaved)
        .set("/backup_name", backup_name(today)))
}

/// So many days an invoice may be in no backup before it is worth a word.
const UNSAVED_DAYS: i64 = 14;

/// What to say about the backup; empty while there is nothing to say.
fn backup_due(
    last: Option<DateTime<Utc>>,
    unsaved_since: Option<DateTime<Utc>>,
    today: NaiveDate,
) -> String {
    let day = |at: DateTime<Utc>| at.with_timezone(&Local).date_naive();
    if unsaved_since.is_none_or(|at| (today - day(at)).num_days() < UNSAVED_DAYS) {
        return String::new();
    }
    match last {
        Some(at) => format!(
            "Die letzte Sicherung ist vom {}. Neuere Rechnungen fehlen darin.",
            shown_date(day(at))
        ),
        None => "Ihre Rechnungen sind noch nicht gesichert.".into(),
    }
}

fn back_up(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(make_backup(backend, request)?.set("/unsaved", ""))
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
    rows.extend(found.iter().map(|r| {
        // What is still to pay, so that the rows add up to the sums.
        let amount = if unpaid { r.amount_due } else { r.gross };
        row(r, amount, today)
    }));
    let owed = if unpaid { owed(&found) } else { String::new() };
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
    Ok(Update::new()
        .set("/rows", rows)
        .set("/owed", owed)
        .set("/waiting", review.len()))
}

/// `Noch zu bekommen: 791,84 €  ·  Noch zu zahlen: 236,10 €`
fn owed(open: &[InvoiceRow]) -> String {
    let sum = |label: &str, direction| {
        let mut sums: BTreeMap<&str, Decimal> = BTreeMap::new();
        for r in open.iter().filter(|r| r.direction == direction) {
            let currency = r.currency.as_deref().unwrap_or("EUR");
            *sums.entry(currency).or_default() += r.amount_due.unwrap_or_default();
        }
        let sums: Vec<String> = sums.iter().map(|(c, sum)| money(*sum, c)).collect();
        (!sums.is_empty()).then(|| format!("{label}: {}", sums.join(" und ")))
    };
    let sides = [
        sum("Noch zu bekommen", Direction::Outgoing),
        sum("Noch zu zahlen", Direction::Incoming),
    ];
    sides
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ·  ")
}

fn draft_row(backend: &dyn Backend, draft: &Draft) -> Result<Value> {
    let name = draft.customer.name.trim();
    let gross = backend.preview(draft)?.gross;
    Ok(json!({
        "id": format!("{DRAFT}{}", draft.id),
        "icon": "arrow-up-right",
        "party": if name.is_empty() { "Ohne Kunden" } else { name },
        "number": "",
        "date": day(draft.date),
        "due": Value::Null,
        "total": money(gross, "EUR"),
        "state": "Entwurf",
        "variant": "ghost",
    }))
}

const DRAFT: &str = "entwurf:";

fn row(invoice: &InvoiceRow, amount: Option<Decimal>, today: NaiveDate) -> Value {
    // Only what is out of the ordinary is worth a word, and only what is
    // still to be done is worth a colour (`outline`, orange in theme.json).
    let (state, variant) = if invoice.cancelled_by.is_some() {
        ("Storniert", "ghost")
    } else if invoice.cancels.is_some() {
        ("Storno", "ghost")
    } else if invoice.status == Status::SetAside {
        ("Beiseitegelegt", "ghost")
    } else if invoice.duplicate_of.is_some() {
        // Booked all the same: settled.
        let open = invoice.status == Status::Review;
        ("Doppelt", if open { "outline" } else { "ghost" })
    } else if invoice.overdue(today) {
        // Before "Zu klären", which has a list of its own.
        ("Überfällig", "outline")
    } else if invoice.status == Status::Review {
        ("Zu klären", "outline")
    } else if !invoice.e_invoice {
        ("Keine E-Rechnung", "ghost")
    } else if invoice.kind == InvoiceKind::CreditNote {
        ("Gutschrift", "ghost")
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
    name.unwrap_or("Ohne Namen")
}

fn show(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = request.text("id");
    Ok(Update::new().go(match id.strip_prefix(DRAFT) {
        Some(draft) => Go::to(Screen::NewInvoice).with("/wanted", draft),
        None => super::invoice::at(id, Screen::Invoices),
    }))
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
            0 => format!("{new} neu"),
            p if p == new => format!("{new} neu, keine E-Rechnung"),
            p => format!("{new} neu ({p} davon keine E-Rechnung)"),
        });
    }
    if known > 0 {
        parts.push(format!("{known} schon vorhanden"));
    }
    match failed {
        0 => {}
        1 => parts.push("1 konnte nicht gelesen werden".into()),
        n => parts.push(format!("{n} konnten nicht gelesen werden")),
    }
    let reasons: Vec<String> = files
        .iter()
        .filter_map(|f| match &f.result {
            Imported::Unreadable { reason } => Some(format!("{}: {reason}", f.name)),
            _ => None,
        })
        .collect();
    const MOST: usize = 4;
    let mut detail = reasons[..reasons.len().min(MOST)].join("\n");
    if reasons.len() > MOST {
        detail.push_str(&format!("\nund {} weitere", reasons.len() - MOST));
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
    use crate::backend::InvoiceId;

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
        assert_eq!(says(None, None), "");
        assert_eq!(says(at("2026-01-01"), None), "");
        assert_eq!(says(None, at("2027-01-07")), "");
        assert_eq!(
            says(None, at("2027-01-06")),
            "Ihre Rechnungen sind noch nicht gesichert."
        );
        assert_eq!(
            says(at("2026-12-03"), at("2026-12-04")),
            "Die letzte Sicherung ist vom 03.12.2026. Neuere Rechnungen fehlen darin."
        );
    }

    #[test]
    fn what_is_owed_is_summed_by_side_and_currency() {
        let row = |direction, currency: &str, amount: i64| InvoiceRow {
            id: InvoiceId::new(),
            direction,
            kind: InvoiceKind::Invoice,
            number: None,
            date: None,
            due_date: None,
            partner: None,
            net: None,
            vat: None,
            gross: None,
            amount_due: Some(Decimal::new(amount, 2)),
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
            received_at: Default::default(),
        };
        let (from_us, to_us) = (Direction::Outgoing, Direction::Incoming);
        assert_eq!(owed(&[]), "");
        assert_eq!(
            owed(&[row(to_us, "EUR", 1050), row(to_us, "EUR", 50)]),
            "Noch zu zahlen: 11,00\u{a0}€"
        );
        assert_eq!(
            owed(&[
                row(to_us, "EUR", 500),
                row(from_us, "USD", 700),
                row(from_us, "EUR", 100),
            ]),
            "Noch zu bekommen: 1,00\u{a0}€ und 7,00\u{a0}$  ·  Noch zu zahlen: 5,00\u{a0}€"
        );
    }
}
