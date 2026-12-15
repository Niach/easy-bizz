//! Rechnungen: drafts, issued and received invoices, and taking files in.

use serde_json::{Value, json};

use super::{Screen, day, money};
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
];

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let some = !backend.invoices(&Filter::default())?.is_empty() || !backend.drafts()?.is_empty();
    let state = if some { "liste" } else { "leer" };
    Ok(list(backend, request)?.set("/state", state))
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
    let mut rows: Vec<Value> = Vec::new();
    if direction != Some(Direction::Incoming) && !waiting {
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
        text: Some(text.into()).filter(|t: &String| !t.is_empty()),
        ..Filter::default()
    };
    rows.extend(backend.invoices(&filter)?.iter().map(row));
    // Put aside is out of the way, but a search still finds it.
    if filter.text.is_some() && !waiting {
        let aside = Filter {
            status: Some(Status::SetAside),
            ..filter
        };
        rows.extend(backend.invoices(&aside)?.iter().map(row));
    }
    let open = backend.invoices(&Filter {
        status: Some(Status::Review),
        ..Filter::default()
    })?;
    Ok(Update::new().set("/rows", rows).set("/waiting", open.len()))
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

fn row(invoice: &InvoiceRow) -> Value {
    // Only what is out of the ordinary is worth a word, and only what is
    // still open is worth a colour (`outline`, orange in theme.json).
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
        "total": invoice.gross.map(|g| match invoice.kind {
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
}
