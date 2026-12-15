//! One invoice: who, what, how much, until when, and whether it is in order.

use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::{Screen, date, money, number, percent, unit, unit_price};
use crate::backend::view::{Content, PartyView};
use crate::backend::{
    Backend, CheckResult, Direction, FindingLevel, InvoiceDetail, InvoiceId, InvoiceKind,
    InvoiceRow, Result, Status, UserError, Verdict,
};
use crate::router::{Ask, Go, OPEN, Request, Route, Update};

pub const ROUTES: &[Route] = &[
    Route::new(OPEN, open),
    Route::new("zurueck", back),
    Route::new("oeffnen", show_original),
    Route::asking("speichern", Ask::Save, save_copy),
    Route::new("stornieren", cancel),
    Route::new("gegenstueck", counterpart),
    Route::new("buchen", book),
    Route::new("ablegen", set_aside),
];

/// The way to an invoice, and back to the screen it came from.
pub(super) fn at(id: &str, from: Screen) -> Go {
    Go::to(Screen::Invoice)
        .with("/id", id)
        .with("/back", from.id())
        .with("/state", "")
}

fn id(request: &Request) -> Result<InvoiceId> {
    let id = request.at("/id").as_str().unwrap_or("");
    id.parse()
        .map_err(|_| UserError::new("Die Rechnung wurde nicht gefunden."))
}

fn open(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let detail = backend.invoice(id(request)?)?;
    let row = &detail.row;
    let related = row.cancelled_by.or(row.cancels);
    let related = match related {
        Some(id) => backend.invoice(id)?.row.number.unwrap_or_default(),
        None => String::new(),
    };
    Ok(Update::new()
        .set("/invoice", shown(&detail, &related))
        .set("/state", "da"))
}

fn kind(row: &InvoiceRow) -> &'static str {
    match row.kind {
        _ if row.cancels.is_some() => "Stornorechnung",
        InvoiceKind::Invoice => "Rechnung",
        InvoiceKind::CreditNote => "Gutschrift",
    }
}

/// Everything the surface shows, as text.
fn shown(detail: &InvoiceDetail, related: &str) -> Value {
    let row = &detail.row;
    let currency = row.currency.as_deref().unwrap_or("EUR");
    let content = detail.content.as_ref();
    let mut line = vec![kind(row).to_string()];
    line.extend(row.number.clone());
    line.push(
        match row.direction {
            Direction::Incoming => "erhalten",
            Direction::Outgoing => "gestellt",
        }
        .into(),
    );
    let mut facts = Vec::new();
    let mut fact = |label: &str, value: Option<String>, strong: bool| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            facts.push(json!({"label": label, "value": value, "strong": strong}));
        }
    };
    let gross = row.gross.map(|g| money(g, currency));
    match content.filter(|c| row.gross.is_some_and(|g| g != c.amount_due)) {
        // Only one amount may look like the one to pay.
        Some(c) => {
            fact("Noch zu zahlen", Some(money(c.amount_due, currency)), true);
            fact("Rechnungsbetrag", gross, false);
        }
        None => fact("Betrag", gross, true),
    }
    fact("Fällig am", row.due_date.map(date), true);
    fact("Rechnungsdatum", row.date.map(date), false);
    if let Some(c) = content {
        fact("Lieferdatum", c.delivery_date.map(date), false);
        if let Some((from, to)) = c.period {
            let text: Vec<String> = [from, to].into_iter().flatten().map(date).collect();
            fact("Zeitraum", Some(text.join(" bis ")), false);
        }
    }
    let (to_cancel, relation) = match (row.cancelled_by, row.cancels) {
        (Some(_), _) => (false, format!("Storniert mit {related}")),
        (_, Some(_)) => (false, format!("Storniert die Rechnung {related}")),
        _ => (
            row.direction == Direction::Outgoing && row.kind == InvoiceKind::Invoice,
            String::new(),
        ),
    };
    // Not an e-invoice: the check says that already, so say what to do.
    let plain = content.is_none() && row.gross.is_none();
    let reasons: Vec<Value> = if row.status == Status::SetAside {
        vec![json!({"text": "Beiseitegelegt. Die Rechnung wird nicht gebucht."})]
    } else if plain && row.duplicate_of.is_none() {
        vec![json!({"text": "Bitte tragen Sie die Rechnungsdaten von Hand ein."})]
    } else {
        // Of a copy, only that it is one.
        let most = if row.duplicate_of.is_some() {
            1
        } else {
            usize::MAX
        };
        detail
            .reasons
            .iter()
            .take(most)
            // Individual rule findings are already listed beside the action.
            .filter(|r| {
                detail.check.verdict != Verdict::RuleErrors
                    || detail.check.rule_findings.is_empty()
                    || !is_rule_summary(&r.text)
            })
            .map(|r| json!({"text": super::bookkeeping::review_text(super::invoices::name(row), &r.text)}))
            .collect()
    };
    json!({
        "title": super::invoices::name(row),
        "line": line.join(" · "),
        "issued": row.direction == Direction::Outgoing,
        "to_cancel": to_cancel,
        "relation": relation,
        "file": detail.file.name,
        "facts": facts,
        "check": check(&detail.check),
        "manual": plain,
        "open": matches!(row.status, Status::Review | Status::SetAside),
        "copy": row.status == Status::Review && row.duplicate_of.is_some(),
        "aside": row.status == Status::SetAside,
        "reasons": reasons,
        "content": content.is_some(),
        "parties": content.map(parties),
        "lines": content.map(|c| lines(c, currency)),
        "sums": content.map(|c| sums(c, row, currency)),
        "payment": content.map(|c| payment(c, currency)),
        "notes": content.map(|c| c.notes.iter().map(|n| json!({"text": n})).collect::<Vec<_>>()),
    })
}

fn is_rule_summary(text: &str) -> bool {
    text == "Eine Angabe in der Rechnung verstößt gegen die Regeln."
        || text
            .strip_suffix(" Angaben in der Rechnung verstoßen gegen die Regeln.")
            .is_some_and(|count| count.parse::<usize>().is_ok())
}

/// The check in plain words. Two things must never look alike: a file that
/// is no e-invoice, and an e-invoice with something to look at.
fn check(check: &CheckResult) -> Value {
    let findings: Vec<Value> = check
        .rule_findings
        .iter()
        .filter(|f| f.level != FindingLevel::Info)
        .map(|f| {
            let rule = f.rule_id.clone().unwrap_or_default();
            let place = f.position.map(|p| format!("Position {p}"));
            let small: Vec<String> = place.into_iter().chain([rule]).collect();
            json!({"text": f.text, "small": small.join(" · ").trim_end_matches(" · ")})
        })
        .collect();
    let format = check.format.clone().unwrap_or_default();
    let (kind, title, text, items) = match check.verdict {
        Verdict::NotEInvoice if matches!(check.format_errors.as_slice(), [p] if p.original == "no embedded invoice XML") =>
            ("keine", "PDF ohne E-Rechnung", String::new(), Vec::new()),
        Verdict::NotEInvoice => (
            "keine",
            "Keine E-Rechnung",
            String::new(),
            check
                .format_errors
                .iter()
                .map(|p| json!({"text": p.text, "small": p.line.map_or(String::new(), |l| format!("Zeile {l}"))}))
                .collect(),
        ),
        Verdict::Ok if findings.is_empty() => ("gut", "Gültige E-Rechnung", format, Vec::new()),
        Verdict::Ok | Verdict::RuleErrors => {
            ("hinweise", "Gültig mit Hinweisen", format, findings)
        }
        Verdict::RulesNotChecked => (
            "offen",
            "E-Rechnung, Inhalt nicht geprüft",
            check.summary.clone(),
            findings,
        ),
    };
    json!({"kind": kind, "title": title, "text": text, "items": items})
}

fn parties(content: &Content) -> Value {
    let party = |role: &str, p: &PartyView| {
        let mut lines = p.address.clone();
        lines.extend(p.country.clone().filter(|c| c != "DE"));
        lines.extend(p.vat_id.as_ref().map(|v| format!("USt-IdNr. {v}")));
        if p.vat_id.is_none() {
            lines.extend(p.tax_number.as_ref().map(|t| format!("Steuernr. {t}")));
        }
        lines.extend(p.email.clone());
        json!({"role": role, "name": p.name, "lines": lines.join("\n")})
    };
    json!([party("Von", &content.seller), party("An", &content.buyer)])
}

fn lines(content: &Content, currency: &str) -> Vec<Value> {
    content
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let per = l
                .price_base
                .map_or(String::new(), |b| format!(" je {}", number(b)));
            json!({
                "id": i.to_string(),
                "depth": l.depth,
                "parent": content.lines.get(i + 1).is_some_and(|next| next.depth > l.depth),
                "name": l.name,
                "more": l.description.clone().filter(|d| *d != l.name),
                "quantity": l.quantity.map(|q| format!("{} {}", number(q), unit(&l.unit))),
                "price": l.price.map(|p| format!("{}{per}", unit_price(p, currency))),
                "vat": l.vat_rate.map(percent),
                "net": l.net.map(|n| money(n, currency)),
            })
        })
        .collect()
}

fn sums(content: &Content, row: &InvoiceRow, currency: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut sum = |label: String, value: Decimal, strong: bool| {
        out.push(json!({"label": label, "value": money(value, currency), "strong": strong}));
    };
    for a in &content.adjustments {
        let word = if a.amount.is_sign_negative() {
            "Nachlass"
        } else {
            "Zuschlag"
        };
        sum(a.reason.clone().unwrap_or(word.into()), a.amount, false);
    }
    if let Some(net) = row.net {
        sum("Netto".into(), net, false);
    }
    for v in &content.vat {
        let label = match (&v.exemption, v.rate) {
            (Some(reason), _) => reason.clone(),
            (None, rate) => format!("Umsatzsteuer {}", percent(rate.unwrap_or_default())),
        };
        sum(label, v.vat, false);
    }
    if let Some(gross) = row.gross {
        sum("Gesamt".into(), gross, gross == content.amount_due);
    }
    if let Some(paid) = content.prepaid.filter(|p| !p.is_zero()) {
        sum("Bereits bezahlt".into(), -paid, false);
    }
    for p in &content.third_party {
        let label = match &p.reason {
            Some(reason) => format!("Für Dritte: {reason}"),
            None => "Für Dritte".into(),
        };
        sum(label, p.amount, false);
    }
    if let Some(rounding) = content.rounding.filter(|r| !r.is_zero()) {
        sum("Rundung".into(), rounding, false);
    }
    if row.gross != Some(content.amount_due) {
        sum("Noch zu zahlen".into(), content.amount_due, true);
    }
    out
}

fn payment(content: &Content, currency: &str) -> Value {
    let p = &content.payment;
    let mut lines = Vec::new();
    lines.extend(p.iban.as_ref().map(|i| format!("IBAN {}", iban(i))));
    lines.extend(
        p.reference
            .as_ref()
            .map(|r| format!("Verwendungszweck {r}")),
    );
    lines.extend(
        p.terms
            .as_ref()
            .map(|t| zugferd::payment_terms(t.trim(), currency)),
    );
    lines.join("\n").into()
}

/// In groups of four.
fn iban(text: &str) -> String {
    let plain: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let groups: Vec<String> = plain.chunks(4).map(|g| g.iter().collect()).collect();
    groups.join(" ")
}

fn back(_: &dyn Backend, request: &Request) -> Result<Update> {
    let from = request.at("/back").as_str().and_then(Screen::from_id);
    Ok(Update::new().go(Go::to(from.unwrap_or_default())))
}

fn show_original(backend: &dyn Backend, request: &Request) -> Result<Update> {
    Ok(Update::new().show(backend.view_copy(id(request)?)?))
}

fn save_copy(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let Some(file) = request.paths.first() else {
        return Err(UserError::new("Es wurde keine Datei ausgewählt."));
    };
    backend.save_copy(id(request)?, file)?;
    Ok(Update::new().done(format!("Gespeichert: {}", file.display())))
}

fn cancel(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let storno = backend.cancel(id(request)?)?;
    let back = request.at("/back").as_str().and_then(Screen::from_id);
    Ok(Update::new()
        .set("/asking", false)
        .done("Stornorechnung erstellt")
        .go(at(&storno.to_string(), back.unwrap_or_default())))
}

fn counterpart(backend: &dyn Backend, request: &Request) -> Result<Update> {
    let row = backend.invoice(id(request)?)?.row;
    let back = request.at("/back").as_str().and_then(Screen::from_id);
    let other = row.cancelled_by.or(row.cancels).or(row.duplicate_of);
    Ok(match other {
        Some(other) => Update::new().go(at(&other.to_string(), back.unwrap_or_default())),
        None => Update::new(),
    })
}

/// Not to be booked, such as a copy: back to the list, which is shorter now.
fn set_aside(backend: &dyn Backend, request: &Request) -> Result<Update> {
    backend.set_aside(id(request)?)?;
    Ok(back(backend, request)?.done("Beiseitegelegt, wird nicht gebucht"))
}

/// To the question accounting has about it.
fn book(_: &dyn Backend, request: &Request) -> Result<Update> {
    let id = id(request)?.to_string();
    Ok(Update::new().go(Go::to(Screen::Bookkeeping).with("/wanted", id)))
}
